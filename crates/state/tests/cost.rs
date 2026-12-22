//! **What a BLOCK costs**, beside the acceptance half in
//! `crates/kernel/tests/cost.rs`.
//!
//! The audit runs on the commit path after every block, and invariant 1 is
//! evaluated over sets: the cold definition computes `1 + U` FULL max-flow
//! queries — all debtors carrying covered credit as one set, and one set per seed member
//! carrying live covered debt — whatever the block contained. What a validator
//! runs is `audit_with_cache`, and the tables below are the pair.
//!
//! `#[ignore]`d for the same reason as the kernel harness: a wall-clock
//! assertion in CI is a flake generator, and what a gate can honestly hold is
//! that this still compiles and still runs. Run it with `just cost`, on an
//! otherwise idle machine, and record the hardware beside any figure quoted
//! from it.

use std::time::Instant;

use edet_state::invariants::{audit, audit_with_cache, AuditCache};
use edet_state::state::State;
use edet_state::types::{Contract, ContractStatus, Key, MemberId};

/// The community `crates/kernel/tests/cost.rs` builds, as ledger state: `n`
/// accounts, `n / 100` founding seed members, and the same deterministic
/// stake graph, so the two halves of the table are measured over one shape
/// rather than two.
///
/// The seed members reach the first slice of ordinary members directly, which
/// is what lets `seed` place one obligation per seed member: the shortest
/// augmenting path to member `u + i * deg` is `source -> seed member i ->
/// member`, so a small reservation there draws through seed member `i` and
/// puts that seed member's own set on the audit's list.
fn community(n: usize, deg: usize, u: usize) -> State {
    let u = u.clamp(1, n - 1);
    let mut st = State::default();
    let key = |i: usize| -> Key {
        let mut k = [0u8; 32];
        k[0..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
        k
    };
    for i in 0..u {
        // 1,000,000 minor units, matching the kernel harness's seed arcs.
        st.add_seed_member(vec![key(i)], 10_000.0).expect("founding seed member");
    }
    for i in u..n {
        st.new_account(vec![key(i)]);
    }
    for i in 0..u {
        for k in 0..deg {
            let d = u + (i * deg + k) % (n - u);
            st.edges.insert((i, d), 50_000);
        }
    }
    for c in u..n {
        for k in 0..deg {
            let d = u + ((c * 7919 + k * 104_729) % (n - u));
            if d != c {
                st.edges.insert((c, d), 10_000);
            }
        }
    }
    st
}

/// Book `per_seed_member` live covered obligations against each seed member's directly
/// reached members, through the ordinary reservation path.
///
/// Returns how many were actually covered. Booking them by hand rather than
/// through `Tx::Sale` keeps this a measurement of the AUDIT: the transition
/// function has its own bond gate, epoch machinery and signature checks, none
/// of which is what a block pays per commit.
fn seed(st: &mut State, deg: usize, per_seed_member: usize, amount: f64) -> usize {
    let u = st.seed_members.len();
    let n = st.members.len();
    let mut booked = 0usize;
    for i in 0..u {
        for j in 0..per_seed_member.min(deg) {
            let debtor = (u + (i * deg + j) % (n - u)) as MemberId;
            // Somebody outside the seed member set holds the claim; who it is
            // does not enter the audit, only that it is neither the debtor nor
            // an account that does not exist.
            let creditor = ((debtor as usize % (n - u - 1)) + u) as MemberId;
            let creditor = if creditor == debtor { debtor + 1 } else { creditor };
            let Some(taken) = st.reserve_capacity(debtor, amount) else { continue };
            if taken.amount() == 0 {
                continue;
            }
            let id = st.next_contract;
            st.next_contract += 1;
            st.contracts.insert(
                id,
                Contract {
                    id,
                    debtor,
                    creditor,
                    outstanding: State::to_minor(amount),
                    original: State::to_minor(amount),
                    maturity_epoch: st.epoch + 30,
                    status: ContractStatus::Active,
                    created_epoch: st.epoch,
                    accepted_epoch: st.epoch,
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
                    owed: edet_state::types::Owed::Creditor,
                    lent: 0,
                    send: None,
                },
            );
            st.contracts.get_mut(&id).expect("just booked").hold(taken);
            let m = st.members.get_mut(&debtor).expect("debtor exists");
            m.debt_out += State::to_minor(amount);
            m.rep.d_in_minor += State::to_minor(amount);
            booked += 1;
        }
    }
    booked
}

/// How many sets invariant 1 will measure: all live debtors carrying covered credit together,
/// plus one per seed member carrying any of them — by a fixed hold, or by the
/// pool, whose routes the audit attributes to the seeds they start from.
fn sets_audited(st: &State) -> usize {
    let mut seed_members: std::collections::BTreeSet<usize> = Default::default();
    let mut any = false;
    for c in st.contracts.values() {
        if c.covered && matches!(c.status, ContractStatus::Active | ContractStatus::Expired) {
            any = true;
            for &(u, _) in &c.held.seed {
                seed_members.insert(u);
            }
        }
    }
    seed_members.extend(st.pool_committed.iter().filter(|&(_, &a)| a > 0).map(|(&u, _)| u));
    usize::from(any) + seed_members.len()
}

#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn one_commit_path_audit_at_four_community_sizes() {
    println!("\n  accounts     edges  seed members   covered   sets   audit per block");
    for n in [1_000usize, 5_000, 10_000, 20_000] {
        let deg = 8;
        let mut st = community(n, deg, (n / 100).max(1));
        let booked = seed(&mut st, deg, 4, 100.0);
        audit(&st).expect("the measured state is a legal one");
        let sets = sets_audited(&st);

        let reps = 5;
        let t0 = Instant::now();
        for _ in 0..reps {
            audit(&st).expect("legal");
        }
        let per = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;
        println!("{n:10}  {:8}  {:12}  {booked:8}  {sets:5}   {per:9.1} ms", st.edges.len(), st.seed_members.len());
    }
    println!();
}

/// Is the block cost a property of community SIZE or of the seed member ratio?
///
/// The table above fixes `U = n/100`, which is a choice and not a rule: the
/// seed member set is open by design (§Standing), so `U` is whatever a community's
/// members have declared. Held at 20,000 accounts, the cost should be linear in
/// `U` — one full capacity query per seed member carrying live covered debt,
/// plus one for the whole debtor set — and this is where that is checked
/// rather than assumed.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn the_block_cost_is_linear_in_the_seed_member_count() {
    let (n, deg) = (20_000usize, 8);
    println!("\n  accounts  seed members   sets   audit per block   per set");
    for u in [20usize, 50, 100, 200, 400] {
        let mut st = community(n, deg, u);
        let booked = seed(&mut st, deg, 4, 100.0);
        assert!(booked > 0, "the scene must carry live covered debt");
        audit(&st).expect("the measured state is a legal one");
        let sets = sets_audited(&st);

        let reps = 3;
        let t0 = Instant::now();
        for _ in 0..reps {
            audit(&st).expect("legal");
        }
        let per = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;
        println!("{n:10}  {:12}  {sets:5}   {per:9.1} ms   {:7.1} ms", st.seed_members.len(), per / sets as f64);
    }
    println!();
}

/// **"They are cheap next to the epoch machinery `begin_block` already ran."**
///
/// That is `Replica::commit_block_unchecked`'s own note beside the audit call,
/// and it is the sentence that puts the audit on the commit path
/// unconditionally — a claim inside the code with nothing gating it, of the
/// same shape as §Implementation's "not per block" one level in.
///
/// What it compares against does not run on almost any block. `EPOCH_SECS` is
/// a day and a block is a consensus round, so `begin_block` returns at its
/// first line when the timestamp repeats, and otherwise falls straight past
/// the `while` without entering it: no decay, no sweep, no release. The epoch
/// machinery is paid **once a day**; the audit is paid **every block**.
///
/// Three columns, on the same state: an ordinary block five seconds on, a
/// block that crosses an epoch boundary (decay over every edge, the crank
/// sweep, the bond release), and the audit.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn the_audit_is_not_cheap_next_to_the_epoch_machinery() {
    println!("\n  accounts   ordinary begin_block   epoch begin_block   audit   audit / epoch-block");
    for n in [1_000usize, 5_000, 10_000, 20_000] {
        let deg = 8;
        let mut st = community(n, deg, (n / 100).max(1));
        seed(&mut st, deg, 4, 100.0);
        // Inside epoch 0, exactly where the tables above measure. Starting
        // any later would advance the epoch first, and 400 days of decay
        // leaves a different (much smaller) graph to audit.
        let t_start = 100;
        st.begin_block(t_start);
        audit(&st).expect("the measured state is a legal one");

        // The ordinary block: a new timestamp inside the same epoch. Nothing
        // to clone away from — no epoch is crossed, so the call touches one
        // field and returns.
        let reps = 1_000;
        let t0 = Instant::now();
        for i in 0..reps {
            st.begin_block(t_start + 1 + i as u64);
        }
        let ordinary = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;

        // The once-a-day block: one epoch crossed, so decay walks every edge
        // and `sweep_cranks` walks the contract book. Cloned OUTSIDE the
        // timer — the copy is the harness's cost and not the block's.
        let reps = 5;
        let mut epoch_block = 0.0;
        for i in 0..reps {
            let mut fresh = st.clone();
            let t0 = Instant::now();
            fresh.begin_block(t_start + (i as u64 + 1) * edet_kernel::constants::EPOCH_SECS);
            epoch_block += t0.elapsed().as_secs_f64() * 1e3;
        }
        let epoch_block = epoch_block / reps as f64;

        let reps = 3;
        let t0 = Instant::now();
        for _ in 0..reps {
            audit(&st).expect("legal");
        }
        let audit_ms = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;

        println!(
            "{n:10}  {ordinary:17.4} ms  {epoch_block:14.2} ms  {audit_ms:8.1} ms  {:12.0}x",
            audit_ms / epoch_block
        );
    }
    println!();
}

/// **"It costs one flow query per seed member, on a set that is small by
/// design."** — `capacity_invariants`, and §Verification in the same words.
///
/// The second half is true and it is not a statement about the cost. A cut is
/// a max-flow over the WHOLE edge map into the set, so what a set costs is a
/// function of `E` and not of `|S|`: the network is built from every edge
/// either way, and the level-graph search visits them all. A reader who takes
/// "small by design" as a reason the family is affordable has read a property
/// of the sets as a property of the price.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn a_sets_price_is_flat_in_its_size() {
    let (n, deg) = (20_000usize, 8);
    let u = (n / 100).max(1);
    let mut st = community(n, deg, u);
    seed(&mut st, deg, 4, 100.0);
    audit(&st).expect("the measured state is a legal one");

    println!("\n  set size   one cut query");
    for size in [1usize, 10, 100, 1_000, 10_000] {
        let set: Vec<MemberId> = (u..u + size).map(|i| i as MemberId).collect();
        let reps = 20;
        let t0 = Instant::now();
        for _ in 0..reps {
            std::hint::black_box(st.gross_capacity_of_set(&set));
        }
        let per = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;
        println!("{size:10}   {per:10.1} ms");
    }
    println!();
}

/// **What the epoch boundary costs**, the one block an ordinary validator
/// still audits whole: decay rewrites every edge free to fall, the journals
/// record `All`, and the cached audit reads the whole state — settling the
/// cut bound by the witness, with no cut computed.
///
/// Both arms on the same state, adjacent in time: `audit` is the cold
/// definition and computes every set; `audit_with_cache` is what a validator
/// runs.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn what_an_epoch_boundary_costs() {
    // A ratio taken back to back survives a box that is not idle; the load
    // average is printed beside the figures, because a wall-clock number
    // without the machine it was taken on is not a measurement.
    let deg = 8;
    println!("\n  accounts       U    definition    commit path    ratio   cuts def / commit");
    for n in [1_000usize, 5_000, 10_000, 20_000] {
        let u = (n / 100).max(1);
        let mut st = community(n, deg, u);
        seed(&mut st, deg, 4, 100.0);
        let t_start = 100;
        st.begin_block(t_start);

        // Warm a cache on the pre-decay state, exactly as a running validator
        // would have one.
        let mut cache = AuditCache::default();
        audit_with_cache(&mut st, &mut cache).expect("the measured state is a legal one");

        // Cross one epoch — which begins `EPOCH_OFFSET_SECS` after its day, so
        // `t_start + EPOCH_SECS` alone lands in the same one. The clone is
        // outside both timers.
        let mut fresh = st.clone();
        let (e0, full) = (fresh.epoch, cache.full_audits());
        fresh.begin_block(t_start + edet_kernel::constants::EPOCH_SECS + edet_kernel::constants::EPOCH_OFFSET_SECS);
        assert_eq!(fresh.epoch, e0 + 1, "the measured block must cross an epoch");

        let t0 = Instant::now();
        audit(&fresh).expect("legal");
        let definition = t0.elapsed().as_secs_f64() * 1e3;

        let before = cache.queries();
        let t0 = Instant::now();
        audit_with_cache(&mut fresh, &mut cache).expect("legal");
        let commit_path = t0.elapsed().as_secs_f64() * 1e3;
        let drew = cache.queries() - before;
        assert_eq!(cache.full_audits(), full + 1, "the boundary is audited whole");

        println!(
            "{n:10}  {u:6}  {definition:9.1} ms  {commit_path:9.1} ms  {:6.1}x   {:8} / {drew}",
            definition / commit_path,
            sets_audited(&fresh)
        );
    }
    println!("  (load average at the time of this run: {})", load_average());
    println!();
}

/// The one-minute load average, printed beside every figure above.
///
/// A wall-clock figure without its machine is not a measurement, and "the
/// machine" includes what else was running on it. This tree has already paid
/// once for a harness that raced itself.
fn load_average() -> String {
    std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|s| s.split_whitespace().next().map(str::to_string))
        .unwrap_or_else(|| "unknown".into())
}

/// **What the delta buys**: the first audit after a restart (whole, and it
/// must be), an audit of an unchanged state, and a block that drew new covered
/// credit through one seed member — the three shapes of block a validator
/// commits between two epoch boundaries.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn what_the_delta_buys() {
    let deg = 8;
    println!("\n  accounts       U        whole       unchanged   one new draw   rows read");
    for n in [1_000usize, 5_000, 10_000, 20_000] {
        let u = (n / 100).max(1);
        let mut st = community(n, deg, u);
        seed(&mut st, deg, 4, 100.0);
        audit(&st).expect("the measured state is a legal one");

        let mut cache = AuditCache::default();
        let t0 = Instant::now();
        audit_with_cache(&mut st, &mut cache).expect("legal");
        let whole = t0.elapsed().as_secs_f64() * 1e3;
        let (q, full) = (cache.queries(), cache.full_audits());

        let reps = 20;
        let t0 = Instant::now();
        for _ in 0..reps {
            audit_with_cache(&mut st, &mut cache).expect("legal");
        }
        let unchanged = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;

        let rows = cache.rows_examined();
        seed(&mut st, deg, 1, 1.0);
        let t0 = Instant::now();
        audit_with_cache(&mut st, &mut cache).expect("legal");
        let one_draw = t0.elapsed().as_secs_f64() * 1e3;
        assert_eq!(cache.queries(), q, "the commit path computes no cut");
        assert_eq!(cache.full_audits(), full, "and reads no whole state between two boundaries");

        println!(
            "{n:10}  {u:6}  {whole:8.1} ms  {unchanged:10.4} ms  {one_draw:10.4} ms   {}",
            cache.rows_examined() - rows
        );
    }
    println!();
}

/// **The two definitions a block is held to, beside what a validator pays for
/// them**: the full state root and the cold audit, each a pass over the whole
/// ledger, against the cached audit of a block that changed nothing.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn a_block_pays_for_the_root_as_well_as_the_audit() {
    println!("\n  accounts  contracts   state root   audit (cold)   audit (block)");
    for n in [1_000usize, 5_000, 10_000, 20_000] {
        let deg = 8;
        let mut st = community(n, deg, (n / 100).max(1));
        let booked = seed(&mut st, deg, 4, 100.0);
        assert!(booked > 0, "the scene must carry live covered debt");
        audit(&st).expect("the measured state is a legal one");

        let reps = 5;
        let t0 = Instant::now();
        for _ in 0..reps {
            edet_state::root::state_root(&st).expect("the measured state has a root");
        }
        let root = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;

        let t0 = Instant::now();
        for _ in 0..reps {
            audit(&st).expect("legal");
        }
        let cold = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;

        // What a validator pays for the audit on a block that changed
        // nothing: the delta is empty.
        let mut cache = AuditCache::default();
        audit_with_cache(&mut st, &mut cache).expect("legal");
        let t0 = Instant::now();
        for _ in 0..reps {
            audit_with_cache(&mut st, &mut cache).expect("legal");
        }
        let block = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;

        println!("{n:10}  {:9}  {root:9.1} ms  {cold:10.1} ms  {block:10.4} ms", st.contracts.len());
    }
    println!();
}

/// **The top of the envelope**: what one bonded transaction and one block cost
/// at three community sizes, and what the write gate's memo takes off the
/// first.
///
/// The gate asks two questions and both read a full pristine max-flow cut
/// (`established`, `bond_headroom`), so an ordinary bonded transaction paid for
/// one or two of them on every write. `GateCache` holds a LOWER BOUND, which
/// settles a threshold whenever it passes — that is the whole reason the
/// billing rule is "the first signer who can pay" rather than "the signer with
/// the most", since two lower bounds cannot rank two signers.
///
/// No cold audit at 100,000: that is a thousand cuts and the row would measure
/// the afternoon rather than the ledger. `one_commit_path_audit_at_four_
/// community_sizes` is where the definition's own cost lives.
/// **The whole-ledger passes a block pays**, side by side on one state.
///
/// Three whole-ledger passes a committed block can pay: the state root, the
/// working copy a block is applied to, and the audit's own bookkeeping. The
/// first two are what this reports — the root as the pair
/// (`where_the_state_roots_time_goes` varies the shape; this one puts the
/// three next to each other), and `State::clone()`, which is what a working
/// copy costs and what a halt flag replaces.
///
/// The third, the audit's structural walks, is the term that remains. It is
/// the only one of the three still linear per block, and what it would take
/// to make it incremental is the journal these already use — which is why
/// this table is the one that frames that decision. Quote the ROW, never a
/// figure from it.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn what_a_block_pays_over_the_whole_ledger() {
    use edet_state::root::{state_root, RootCache};

    let reps = 5;
    let key = |i: usize| -> Key {
        let mut k = [0u8; 32];
        k[0..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
        k
    };
    println!("\n  {} — the whole-ledger passes a block pays", load_average());
    println!("  {:>10}  {:>14}  {:>14}  {:>14}", "rows", "root (defn)", "root (block)", "working copy");
    for n in [1_000usize, 10_000, 50_000, 100_000] {
        // The farm's shape — one member and one in-edge per seat — because
        // that is the state whose growth this is about.
        let mut st = State::default();
        st.add_seed_member(vec![key(0)], 10_000.0).expect("founding seed member");
        for i in 1..n {
            st.new_account(vec![key(i)]);
            st.edges.insert((i - 1, i), 10_000);
        }

        state_root(&st).expect("root");
        let t0 = Instant::now();
        for _ in 0..reps {
            state_root(&st).expect("root");
        }
        let definition = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;

        let mut cache = RootCache::default();
        cache.refresh(&mut st).expect("the warm-up build");
        let t0 = Instant::now();
        for _ in 0..reps {
            st.members.get_mut(&1).expect("member 1").debt_out += 1;
            st.edges.touch(&(1, 2));
            cache.refresh(&mut st).expect("root");
        }
        let block = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;

        let _ = st.clone();
        let t0 = Instant::now();
        for _ in 0..reps {
            let copy = st.clone();
            std::hint::black_box(&copy);
        }
        let copy = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;

        println!("  {n:>10}  {definition:>11.1} ms  {block:>11.3} ms  {copy:>11.1} ms");
    }
    println!();
}

/// **Where the state root's time actually goes**, as the PAIR: the
/// definition's full build against what an ordinary block and an epoch
/// boundary cost through the cache.
///
/// `state_root` is a pure function of a `State` and rebuilds every leaf;
/// `RootCache::refresh` is what a validator runs, and rehashes the rows the
/// block wrote and the paths above them. The two agree on every state — the
/// swarm driver holds them to it after every transition — so what varies
/// here is only the work, and a figure without its pair says nothing.
///
/// The definition still has two terms with nothing in common but the word
/// "leaf": one small leaf per row across the four record sections and the
/// stake rows, and a scalar leaf plus a fixed-width replay window that grow
/// with neither. So this varies the member count at a fixed edge count, then
/// the edge count at a fixed member count.
///
/// The last block is the shape a wash farm produces — one member and one
/// in-edge per seat — because that is the state whose growth this is about,
/// and the cached column is what the change to that state's cost per block
/// actually is.
///
/// **The block column is the OUT-DEGREE of the accounts the block touched**,
/// not the size of the ledger: a stake row is one leaf per creditor, so
/// writing an edge re-encodes that creditor's whole row and nothing else.
/// The two shapes in the table say it plainly — a farm seat has one out-edge
/// and its block stays at hundredths of a millisecond from 1,000 rows to
/// 250,000, while the middle blocks fill every edge onto the first creditor
/// and its block rises with that one row. Both are bounded by the row the
/// writer owns rather than by the graph.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn where_the_state_roots_time_goes() {
    use edet_state::root::RootCache;

    let reps = 5;
    let time = |st: &State| -> f64 {
        edet_state::root::state_root(st).expect("a root");
        let t0 = Instant::now();
        for _ in 0..reps {
            edet_state::root::state_root(st).expect("a root");
        }
        t0.elapsed().as_secs_f64() * 1e3 / reps as f64
    };
    // What a validator pays: an ordinary block, which writes one member row
    // and one stake edge — the shape of an acceptance — and the boundary
    // block, where every salt changes and the tree is rebuilt whole.
    let cached = |st: &State| -> (f64, f64) {
        let mut st = st.clone();
        let mut cache = RootCache::default();
        cache.refresh(&mut st).expect("the warm-up build");
        let t0 = Instant::now();
        for _ in 0..reps {
            st.members.get_mut(&1).expect("member 1").debt_out += 1;
            st.edges.touch(&(1, 2));
            cache.refresh(&mut st).expect("a root");
        }
        let block = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;
        let t0 = Instant::now();
        for _ in 0..reps {
            st.epoch += 1;
            cache.refresh(&mut st).expect("a root");
        }
        let boundary = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;
        (block, boundary)
    };
    let row = |members: usize, edges: usize, st: &State| {
        let (block, boundary) = cached(st);
        println!("  {members:>10}  {edges:>10}  {:>9.1} ms  {:>9.3} ms  {:>9.1} ms", time(st), block, boundary);
    };
    let header = || {
        println!("  {:>10}  {:>10}  {:>12}  {:>12}  {:>12}", "members", "edges", "definition", "block", "boundary");
    };
    let key = |i: usize| -> Key {
        let mut k = [0u8; 32];
        k[0..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
        k
    };
    // A state with exactly `members` rows and exactly `edges` stake edges, and
    // nothing else — built directly, because what is being measured is the
    // commitment and not the transition function.
    let scene = |members: usize, edges: usize| -> State {
        let mut st = State::default();
        st.add_seed_member(vec![key(0)], 10_000.0).expect("founding seed member");
        for i in 1..members {
            st.new_account(vec![key(i)]);
        }
        // Exactly `edges` DISTINCT pairs, enumerated rather than hashed into
        // place: a generator that collides silently caps the edge count at the
        // member count, and then the column varies nothing.
        let mut placed = 0usize;
        'fill: for c in 1..members {
            for d in 1..members {
                if c == d {
                    continue;
                }
                st.edges.insert((c, d), 10_000);
                placed += 1;
                if placed >= edges {
                    break 'fill;
                }
            }
        }
        st
    };

    println!("\n  {} — one block's state root, by what grew", load_average());

    println!("\n  members varying, edges fixed at 2,000 (the RECORD-leaf term)");
    header();
    for n in [1_000usize, 5_000, 10_000, 20_000, 40_000] {
        let st = scene(n, 2_000);
        row(n, st.edges.len(), &st);
    }

    println!("\n  edges varying, members fixed at 2,000 (the STAKE-row term)");
    header();
    for e in [1_000usize, 10_000, 50_000, 100_000, 200_000] {
        let st = scene(2_000, e);
        row(st.members.len(), st.edges.len(), &st);
    }

    println!("\n  members fixed at 100,000, edges varying — the two terms, separated");
    header();
    for e in [2_000usize, 50_000, 100_000, 200_000, 400_000] {
        let st = scene(100_000, e);
        row(st.members.len(), st.edges.len(), &st);
    }

    println!("\n  the shape a wash farm produces — one member and one in-edge per seat");
    header();
    for n in [1_000usize, 10_000, 50_000, 100_000, 250_000] {
        let mut st = State::default();
        st.add_seed_member(vec![key(0)], 10_000.0).expect("founding seed member");
        for i in 1..n {
            st.new_account(vec![key(i)]);
            // Every seat is reached by exactly one edge from the row before
            // it, which is what a chain of washes leaves behind.
            st.edges.insert((i - 1, i), 10_000);
        }
        row(st.members.len(), st.edges.len(), &st);
    }
    println!();
}

#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn the_top_of_the_envelope() {
    use edet_state::bond::{admits, admits_with_cache, GateCache};
    use edet_state::tx::Tx;
    use edet_state::types::Party;

    println!(
        "\n  accounts  seed members   root (full)  root (block)   gate (cold)   gate (memo)   reserve 100   resident"
    );
    for n in [20_000usize, 50_000, 100_000] {
        let u = n / 100;
        let mut st = community(n, 8, u);
        let booked = seed(&mut st, 8, 4, 100.0);
        assert!(booked > 0, "the scene must carry live covered debt");
        let key = |i: usize| -> Key {
            let mut k = [0u8; 32];
            k[0..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
            k
        };
        // An ordinary trade between two established members, signed by both.
        let tx = Tx::Sale {
            seller: Party::Member(0),
            buyer: Party::Member(u as u64 + 1),
            amount: 100.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        };
        let signers = [key(0), key(u + 1)];

        let reps = 5;
        let t0 = Instant::now();
        for _ in 0..reps {
            edet_state::root::state_root(&st).expect("root");
        }
        let root = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;

        // What a validator actually pays for the commitment on an ordinary
        // block: the rows it wrote and the paths above them. The definition
        // above is the epoch boundary, and the pair is the figure to quote.
        let block = {
            let mut probe = st.clone();
            let mut cache = edet_state::root::RootCache::default();
            cache.refresh(&mut probe).expect("the warm-up build");
            let t0 = Instant::now();
            for _ in 0..reps {
                probe.members.get_mut(&1).expect("member 1").debt_out += 1;
                probe.edges.touch(&(1, 2));
                cache.refresh(&mut probe).expect("root");
            }
            t0.elapsed().as_secs_f64() * 1e3 / reps as f64
        };

        let _ = admits(&st, &tx, &signers);
        let t0 = Instant::now();
        for _ in 0..reps {
            let _ = admits(&st, &tx, &signers);
        }
        let cold = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;

        let mut gate = GateCache::default();
        let _ = admits_with_cache(&st, &tx, &signers, &mut gate);
        let warm = gate.queries();
        let t0 = Instant::now();
        for _ in 0..reps {
            let _ = admits_with_cache(&st, &tx, &signers, &mut gate);
        }
        let memo = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;
        assert_eq!(gate.queries(), warm, "a warm memo must compute no cut inside one epoch");

        // What the acceptance itself pays past the gate: one limited
        // reservation, which is the query `Tx::Sale` runs once.
        let t0 = Instant::now();
        let mut probe = st.clone();
        for _ in 0..reps {
            let _ = probe.reserve_capacity_minor(u as u64 + 1, 10_000);
        }
        let reserve = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;

        println!(
            "{n:10}  {u:12}  {root:9.1} ms  {block:9.3} ms  {cold:10.1} ms  {memo:10.2} ms  {reserve:9.1} ms  {}",
            resident()
        );
    }
    println!();
}

/// **What a SEATING acceptance costs against a plain one.**
///
/// The same covered sale twice, and the only difference is whether the buyer
/// already has a row: a member a seed member stakes directly is an ordinary
/// acceptance, a key with no row is seated by it, on the sponsor's guarantee.
/// So what the pair isolates is the seat and
/// nothing else — the gate's `can_seat_minor`, which is a limited cut on the
/// write layer, and the write's `reserve_seat`, which is that cut plus the
/// augmentation it keeps. About two reserves is the expectation.
///
/// Driven through the real transition function, because the claim is about
/// what an ACCEPTANCE costs and a probe that called the two kernel queries by
/// hand would be measuring a shape the ledger does not run.
///
/// **A ratio, in one sitting, and never a lone figure.** The same probe on the
/// same tree reads 81.7 ms for a full 20,000-account query on a busy box and
/// 25.2 ms on a quiet one, so the pair is what a claim may rest on. The
/// conditions are interleaved and the least of five rounds kept on each side,
/// because a box that drifts under one condition and not the other is the
/// loaded box the pair exists to avoid.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn a_seating_acceptance_against_a_plain_one() {
    use edet_state::tx::Tx;
    use edet_state::types::Party;

    let deg = 8;
    let reps = 20u32;
    // A key nobody has a row for, in a namespace `community`'s own keys — the
    // big-endian index — cannot collide with.
    let stranger = |round: u32, i: u32| -> Key {
        let mut k = [0x7Eu8; 32];
        k[0..4].copy_from_slice(&round.to_be_bytes());
        k[4..8].copy_from_slice(&i.to_be_bytes());
        k
    };
    let sponsor_key = |u: usize| -> Key {
        let mut k = [0u8; 32];
        k[0..8].copy_from_slice(&(u as u64 + 1).to_be_bytes());
        k
    };

    println!("\n  accounts             U        plain      seating       ratio   load {}", load_average());
    for n in [1_000usize, 5_000, 10_000, 20_000] {
        let u = (n / 100).max(1);
        let mut base = community(n, deg, u);
        // Both conditions pay a real bond, so the pair is not measuring the
        // free allowance carrying one side and not the other — a seat is never
        // allowance-covered and an ordinary trade usually is.
        base.params.bond_free_allowance = 0;
        // A member the seed reaches directly, so the augmenting path is one hop
        // under both conditions and the difference is the seat.
        let sponsor = u as MemberId;
        let sk = sponsor_key(u);

        let accept = |counterparty: Party| Tx::Sale {
            seller: Party::Member(sponsor),
            buyer: counterparty,
            amount: 1.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        };
        let mut id = 0u64;
        let mut next_id = || {
            id += 1;
            let mut b = [0u8; 32];
            b[0..8].copy_from_slice(&id.to_be_bytes());
            b
        };

        let (mut plain, mut seating) = (f64::MAX, f64::MAX);
        for round in 0..5u32 {
            // The plain side sells to members that ALREADY have a row and a
            // seed member's stake behind them, so the purchase is covered as
            // the seating one is and the difference is the seat: a buyer whose
            // cover its own earlier purchase drew would be a trade past
            // capacity, a full maximum flow, and measure that instead.
            let mut probe = base.clone();
            let t0 = Instant::now();
            for i in 0..reps {
                let buyer = (u + 1 + i as usize) as MemberId;
                let bk = sponsor_key(buyer as usize);
                edet_state::apply(&mut probe, accept(Party::Member(buyer)), next_id(), 8, &[bk, sk], 0)
                    .expect("an ordinary acceptance against a member that exists");
                let row = &probe.contracts[&(probe.next_contract - 1)];
                assert!(row.covered && row.uncovered == 0, "the plain acceptance is covered whole");
            }
            plain = plain.min(t0.elapsed().as_secs_f64() * 1e3 / reps as f64);

            let mut probe = base.clone();
            let t0 = Instant::now();
            for i in 0..reps {
                let k = stranger(round + 100, i);
                edet_state::apply(&mut probe, accept(Party::Key(k)), next_id(), 8, &[k, sk], 0)
                    .expect("and the same acceptance, seating the counterparty");
            }
            seating = seating.min(t0.elapsed().as_secs_f64() * 1e3 / reps as f64);
        }
        println!("{n:10}  {u:12}  {plain:9.3} ms  {seating:9.3} ms  {:9.2}x", seating / plain.max(1e-9));
    }
    println!();
}

/// This process's resident set, read off `/proc/self/statm` — the one figure a
/// community-size budget needs that no timer gives.
fn resident() -> String {
    resident_mb().map_or_else(|| "n/a".into(), |mb| format!("{mb} MB"))
}

/// [`resident`] in megabytes, or nothing where `/proc` cannot say.
fn resident_mb() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().nth(1).and_then(|f| f.parse().ok()).unwrap_or(0);
    Some(pages * 4096 / (1024 * 1024))
}

/// **A partial settlement of a covered obligation costs what a shrink costs,
/// not what a network build costs.** Both arms on one community in one
/// sitting: a covered partial repayment, whose hold shrinks, against an
/// uncovered one, which holds nothing. The covered arm's creditor already stakes
/// its debtor for more than the repayments reach, so it writes no stake and
/// asks no capacity (`apply::Conferrable`): what it reads is the shrink, well
/// under one network build. The uncovered arm's cumulative repayment raises its
/// edge each time, and each raise costs the capacity query the stake's cap
/// needs.
#[test]
#[ignore]
fn a_partial_settlement_costs_a_shrink_and_not_a_build() {
    use edet_state::tx::Tx;
    use edet_state::types::Party;
    use edet_swarm::driver::{Audit, Driver};
    let key = |i: usize| -> Key {
        let mut k = [0u8; 32];
        k[0..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
        k
    };
    for (n, deg, u) in [(2_000usize, 8usize, 20usize), (10_000, 8, 100)] {
        let mut st = community(n, deg, u);
        let orphan_key = [0x64u8; 32];
        let orphan = st.new_account(vec![orphan_key]);
        let mut d = Driver::new(st).audit_mode(Audit::Off);
        let (debtor, creditor) = (u as u64, (u + 1) as u64);
        let covered = d.st.next_contract;
        d.ok(
            Tx::Sale {
                seller: Party::Member(creditor),
                buyer: Party::Member(debtor),
                amount: 400.0,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            &[key(debtor as usize), key(creditor as usize)],
        );
        assert!(d.st.contracts[&covered].covered);
        d.ok(
            Tx::Sale {
                seller: Party::Member(creditor),
                buyer: Party::Member(orphan),
                amount: 400.0,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            &[key(creditor as usize), orphan_key],
        );
        let rounds = 100u32;
        // The smallest partial the floor admits, which is NOT a 128th of
        // 400.00. That is 3.125, and 3.125 is not on the ledger's grid:
        // `to_minor` snaps to the nearest minor unit only within `MINOR_SNAP`
        // and floors otherwise, so a half-cent floors away to 312, and
        // 312 * MAX_INSTALLMENTS < 40000 is below the installment floor — the
        // row refuses it as ET-CTR-004 rather than measuring anything. The
        // floor is a share of the ORIGINAL, so the admissible amount is
        // ceil(40000 / 128) = 313 minor units.
        let t0 = Instant::now();
        for _ in 0..rounds {
            d.ok(Tx::repayment(orphan, creditor, 3.13), &[orphan_key, key(creditor as usize)]);
        }
        let plain = t0.elapsed();
        let t1 = Instant::now();
        for _ in 0..rounds {
            d.ok(Tx::repayment(debtor, creditor, 3.13), &[key(debtor as usize), key(creditor as usize)]);
        }
        let flow = t1.elapsed();
        println!(
            "{n} accounts, {} edges: uncovered partial repayment {:.4} ms, covered {:.4} ms, ratio {:.1}x",
            d.st.edges.len(),
            plain.as_secs_f64() * 1e3 / rounds as f64,
            flow.as_secs_f64() * 1e3 / rounds as f64,
            flow.as_secs_f64() / plain.as_secs_f64().max(1e-9)
        );
    }
}

/// `k` islands of `s` accounts, each [`community`]'s shape inside its own id
/// range — `s / 100` seed members and eight stakes per account, none crossing
/// between islands. `k = 1` is one connected community.
fn islands(k: usize, s: usize) -> State {
    let (u, deg) = ((s / 100).max(1), 8);
    let key = |i: usize| -> Key {
        let mut k = [0u8; 32];
        k[0..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
        k
    };
    let mut st = State::default();
    for isl in 0..k {
        let base = isl * s;
        for i in 0..u {
            st.add_seed_member(vec![key(base + i)], 10_000.0).expect("founding seed member");
        }
        for i in u..s {
            st.new_account(vec![key(base + i)]);
        }
        for i in 0..u {
            for j in 0..deg {
                st.edges.insert((base + i, base + u + (i * deg + j) % (s - u)), 50_000);
            }
        }
        for c in u..s {
            for j in 0..deg {
                let d = u + ((c * 7919 + j * 104_729) % (s - u));
                if d != c {
                    st.edges.insert((base + c, base + d), 10_000);
                }
            }
        }
    }
    st
}

/// The key the harness seats account `i` with.
fn seat_key(i: usize) -> Key {
    let mut k = [0u8; 32];
    k[0..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
    k
}

/// **Buyers whose cut lies one stake behind their own**, one a round, seated
/// beside the first island: each backed at 10,000 by eight accounts seated
/// for it, each of those backed at 100 by a member of the island. The cut
/// around the buyer carries 80,000, the flow 800.
fn thin_backed(st: &mut State, u: usize, s: usize, rounds: usize) -> Vec<MemberId> {
    let mut buyers = Vec::new();
    for r in 0..rounds {
        let buyer = st.new_account(vec![seat_key(st.next_member as usize)]);
        for j in 0..8 {
            let backer = st.new_account(vec![seat_key(st.next_member as usize)]);
            let member = u + 101 + (r * 37 + j * 1_009) % (s - u - 101);
            st.edges.insert((backer as usize, buyer as usize), 10_000);
            st.edges.insert((member, backer as usize), 100);
        }
        buyers.push(buyer);
    }
    buyers
}

/// The harness's trade: `buyer` buys `amount` of member 0, a seed member, on
/// thirty epochs. What it took, in milliseconds, and the row it booked.
fn sale(
    st: &mut State,
    gate: &mut edet_state::bond::GateCache,
    id: &mut u64,
    buyer: MemberId,
    amount: f64,
) -> (f64, Contract) {
    use edet_state::tx::Tx;
    use edet_state::types::Party;
    *id += 1;
    let mut tx_id = [0u8; 32];
    tx_id[..8].copy_from_slice(&id.to_be_bytes());
    let before = st.next_contract;
    let not_after = st.epoch + 5;
    let t0 = Instant::now();
    edet_state::apply_with_cache(
        st,
        Tx::Sale {
            seller: Party::Member(0),
            buyer: Party::Member(buyer),
            amount,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        tx_id,
        not_after,
        &[seat_key(0), seat_key(buyer as usize)],
        1_000,
        gate,
    )
    .expect("a trade");
    (t0.elapsed().as_secs_f64() * 1e3, (*st.contracts[&before]).clone())
}

/// One covered trade, one trade past capacity whose cut is the buyer's own
/// stakes, and one whose cut lies a stake behind them ([`thin_backed`]), each
/// followed by the commit-path audit and the incremental root, as a validator
/// runs them, five times over; the least of each kept. Trades inside the
/// first island.
fn trade_and_block(k: usize, s: usize) -> [f64; 5] {
    let (u, deg) = ((s / 100).max(1), 8);
    let mut st = islands(k, s);
    let thin = thin_backed(&mut st, u, s, 5);
    st.begin_block(1_000);
    let mut cache = AuditCache::default();
    audit_with_cache(&mut st, &mut cache).expect("legal");
    let mut root = edet_state::root::RootCache::default();
    root.refresh(&mut st).expect("the warm-up build");
    let mut gate = edet_state::bond::GateCache::default();
    let mut id = 0u64;
    let mut best = [f64::MAX; 5];
    for (r, &thin) in thin.iter().enumerate() {
        for (arm, amount) in [(0usize, 1.0f64), (1, 1_000_000_000.0), (2, 1_000_000_000.0)] {
            let buyer = if arm == 2 { thin } else { (u + arm + (r * deg) % (s - u)) as u64 };
            let (took, row) = sale(&mut st, &mut gate, &mut id, buyer, amount);
            best[arm] = best[arm].min(took);
            assert!(row.covered, "every arm is covered as far as the region reaches");
            assert_eq!(row.uncovered > 0, arm > 0, "the first arm is covered whole and the others cannot be");
            if arm == 2 {
                assert_eq!(row.covered_part(), 800, "the thin backers' cut");
            }
            let t0 = Instant::now();
            audit_with_cache(&mut st, &mut cache).expect("legal");
            best[3] = best[3].min(t0.elapsed().as_secs_f64() * 1e3);
            let t0 = Instant::now();
            root.refresh(&mut st).expect("root");
            best[4] = best[4].min(t0.elapsed().as_secs_f64() * 1e3);
        }
    }
    best
}

/// **One ledger to a million accounts: a trade is priced by its region, a
/// block by what it wrote.** Two shapes: one connected community of `n`, and
/// `k` islands of 10,000 that share the ledger and no stake. In the second
/// every trade is inside one island, so what a trade costs as `k` grows is
/// what the other communities cost it — nothing, when the query builds its
/// region (`flow::Graph`). Past capacity twice: behind the buyer's own cut,
/// and behind one a stake deeper (`thin`). The audit and the root read the
/// block.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn one_ledger_to_a_million_accounts() {
    println!("\n  {} — ms, least of five", load_average());
    println!(
        "  {:>12} {:>9}  {:>11} {:>11} {:>11}  {:>11} {:>10}   resident",
        "shape", "accounts", "covered", "past cap", "thin", "audit", "root"
    );
    let rows =
        [(1usize, 20_000usize), (1, 100_000), (1, 300_000), (1, 1_000_000), (10, 10_000), (30, 10_000), (100, 10_000)];
    // `EDET_COST_ACCOUNTS` names the ledgers' sizes (`k * s`) to run alone.
    let only = std::env::var("EDET_COST_ACCOUNTS").ok().map(|_| cost_sizes(&[]));
    for (k, s) in rows
        .into_iter()
        .filter(|&(k, s)| only.as_ref().is_none_or(|o| o.contains(&(k * s))))
    {
        let [yes, no, thin, audit, root] = trade_and_block(k, s);
        let shape = if k == 1 { "connected".to_string() } else { format!("{k} islands") };
        println!(
            "  {shape:>12} {:>9}  {yes:>11.2} {no:>11.2} {thin:>11.2}  {audit:>11.3} {root:>10.3}   {}",
            k * s,
            resident()
        );
    }
    println!();
}

/// **A trade past a cut no ball shuts**: a satellite of a tenth as many
/// accounts again, eight stakes each among themselves and no seed member,
/// hung off one connected community of `n` by one stake of 1,000. Its
/// members' own cuts carry 80,000; the satellite's carries the bridge, and
/// no ball the walk tries around a member holds the satellite whole. Each
/// round buys on a copy of the one state, so every round finds the bridge
/// free; beside the trade, the build of the buyer's whole network alone
/// (`flow::capacity` limited to nothing), and how many of those the trade
/// costs.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn a_trade_past_a_cut_no_ball_shuts() {
    use edet_kernel::flow;
    println!("\n  {} — ms, least of five", load_average());
    println!("  {:>9}  {:>11} {:>11} {:>8}", "accounts", "past cap", "one build", "ratio");
    for n in cost_sizes(&[20_000, 100_000, 300_000, 1_000_000]) {
        let mut st = islands(1, n);
        let (u, sat) = ((n / 100).max(1), n / 10);
        let first = st.next_member as usize;
        for _ in 0..sat {
            st.new_account(vec![seat_key(st.next_member as usize)]);
        }
        for c in 0..sat {
            for j in 0..8 {
                let d = (c * 7919 + j * 104_729) % sat;
                if d != c {
                    st.edges.insert((first + c, first + d), 10_000);
                }
            }
        }
        st.edges.insert((u + 101, first), 1_000);
        st.begin_block(1_000);
        let mut gate = edet_state::bond::GateCache::default();
        let mut id = 0u64;
        let (mut trade, mut build) = (f64::MAX, f64::MAX);
        let seeds: Vec<(usize, u64)> = st.seed_members.iter().map(|(&i, &v)| (i as usize, v)).collect();
        for r in 0..5 {
            let buyer = (first + 1 + r * 97 % (sat - 1)) as MemberId;
            let mut copy = st.clone();
            let (took, row) = sale(&mut copy, &mut gate, &mut id, buyer, 1_000_000_000.0);
            trade = trade.min(took);
            assert_eq!(row.covered_part(), 1_000, "the bridge");
            let t0 = Instant::now();
            let none = flow::capacity(
                st.edges.graph(),
                &st.reserved,
                &st.committed,
                &seeds,
                &[buyer as usize],
                st.next_member as usize,
                0,
            );
            build = build.min(t0.elapsed().as_secs_f64() * 1e3);
            assert_eq!(none, 0);
        }
        println!("  {:>9}  {trade:>11.1} {build:>11.1} {:>7.1}x", n + sat, trade / build);
    }
    println!();
}

/// **What a payment that stakes costs beside one that stakes nobody**, on one
/// connected community. A payment pays down the debts of the member it buys
/// from and stakes that member from its payer, capped by what the payer may
/// confer: the first trade between a fresh pair, the seller owing the
/// community what it bought on cover, reads the payer's conferrable once. The
/// first arm is the covered trade of `one_ledger_to_a_million_accounts` (the
/// seller owes nothing, so nobody is staked); the second is the staking one.
/// Both arms on one state, adjacent in time, least of five; quote the RATIO
/// of the second to the first, and the second against the same harness on
/// another build of the tree.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn what_a_payment_that_stakes_costs() {
    use edet_state::tx::Tx;
    use edet_state::types::Party;
    println!("\n  {} — ms, least of five", load_average());
    println!("  {:>9}  {:>12} {:>12}  {:>6}", "accounts", "stakes none", "stakes", "ratio");
    for s in [20_000usize, 100_000] {
        let key = |i: usize| -> Key {
            let mut k = [0u8; 32];
            k[0..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
            k
        };
        let (u, deg) = ((s / 100).max(1), 8);
        let mut st = islands(1, s);
        st.begin_block(1_000);
        let mut gate = edet_state::bond::GateCache::default();
        let mut id = 0u64;
        let mut best = [f64::MAX; 2];
        let mut trade = |st: &mut State, seller: usize, buyer: usize, amount: f64, signers: &[Key]| -> f64 {
            id += 1;
            let mut tx_id = [0u8; 32];
            tx_id[..8].copy_from_slice(&id.to_be_bytes());
            let not_after = st.epoch + 5;
            let t0 = Instant::now();
            edet_state::apply_with_cache(
                st,
                Tx::Sale {
                    seller: Party::Member(seller as u64),
                    buyer: Party::Member(buyer as u64),
                    amount,
                    maturity_epochs: 30,
                    arb: None,
                    offline: None,
                },
                tx_id,
                not_after,
                signers,
                1_000,
                &mut gate,
            )
            .expect("a trade");
            t0.elapsed().as_secs_f64() * 1e3
        };
        for r in 0..5usize {
            // Seed member 0 reaches the sellers directly, the next seed
            // members the buyers: each buyer and seller are a fresh pair.
            let (seller, buyer, plain) = (u + r, u + deg * (r + 1), u + deg * (r + 7));
            assert!(!st.edges.contains_key(&(buyer, seller)), "a fresh pair");
            trade(&mut st, 0, seller, 4.0, &[key(0), key(seller)]);
            assert!(st.members[&(seller as u64)].debt_out > 0, "the seller owes the community");
            let had = st.edges.len();
            let owes = trade(&mut st, seller, buyer, 2.0, &[key(seller), key(buyer)]);
            assert!(st.edges.get(&(buyer, seller)).is_some(), "the payment staked its seller");
            assert_eq!(st.edges.len(), had + 1, "and nobody else");
            best[1] = best[1].min(owes);
            let none = trade(&mut st, 0, plain, 2.0, &[key(0), key(plain)]);
            best[0] = best[0].min(none);
        }
        println!("  {s:>9}  {:>12.2} {:>12.2}  {:>6.2}", best[0], best[1], best[1] / best[0]);
    }
    println!();
}

/// **The stake query itself, whole against up to its amount**, on one state,
/// adjacent in time: a payer's conferrable as the unbounded reading finds it
/// (a full maximum flow, the pool's reverse arcs opened) and up to the amount
/// it stakes (`State::conferrable_minor_up_to`). Every buyer here confers far
/// more than the amount, as a covered trade's payer does. Quote the RATIO.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn what_a_stake_query_costs_up_to_its_amount() {
    println!("\n  {} — ms, least of five", load_average());
    println!("  {:>9}  {:>10} {:>10}  {:>6}", "accounts", "whole", "up to", "ratio");
    for s in [20_000usize, 100_000, 300_000] {
        let st = islands(1, s);
        let (u, deg) = ((s / 100).max(1), 8);
        let amount = State::to_minor(2.0);
        let mut best = [f64::MAX; 2];
        for r in 0..5usize {
            let buyer = (u + deg * (r + 1)) as u64;
            let t0 = Instant::now();
            let whole = std::hint::black_box(st.conferrable_minor(buyer));
            best[0] = best[0].min(t0.elapsed().as_secs_f64() * 1e3);
            let t0 = Instant::now();
            let up_to = std::hint::black_box(st.conferrable_minor_up_to(buyer, amount));
            best[1] = best[1].min(t0.elapsed().as_secs_f64() * 1e3);
            assert_eq!(up_to, whole.min(amount), "the same stake either way");
            assert!(whole > amount, "the payer confers more than it stakes");
        }
        println!("  {s:>9}  {:>10.2} {:>10.2}  {:>6.1}", best[0], best[1], best[0] / best[1]);
    }
    println!();
}

/// **A thread keeps a bounded amount of its pooled networks, whatever ledger it
/// once searched.** One connected ledger of a million accounts and eight
/// million stakes, one trade past its cap, whose region goes whole: the network
/// it builds has sixteen million arcs, about 72 bytes an edge. When the query
/// returns, the thread's pool keeps `flow::POOL_KEEP_ARCS` of room at most in
/// any vector, not the largest network it ever built. The resident set before
/// and after is printed beside it.
#[test]
#[ignore = "a million accounts: run with `just cost`, not in CI"]
fn a_pooled_network_is_given_back_above_the_threshold() {
    use edet_kernel::flow::{pooled_arcs, POOL_KEEP_ARCS};
    use edet_state::tx::Tx;
    use edet_state::types::Party;
    let key = |i: usize| -> Key {
        let mut k = [0u8; 32];
        k[0..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
        k
    };
    let s = 1_000_000;
    let mut st = islands(1, s);
    st.begin_block(1_000);
    println!("\n  {} stakes, resident {} before the trade", st.edges.len(), resident());
    let debtor = (s / 100 + 1) as u64;
    let mut gate = edet_state::bond::GateCache::default();
    let not_after = st.epoch + 5;
    edet_state::apply_with_cache(
        &mut st,
        Tx::Sale {
            seller: Party::Member(0),
            buyer: Party::Member(debtor),
            amount: 1_000_000_000.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        [1u8; 32],
        not_after,
        &[key(0), key(debtor as usize)],
        1_000,
        &mut gate,
    )
    .expect("a trade");
    let kept = pooled_arcs();
    println!("  pooled room {kept} arcs (threshold {POOL_KEEP_ARCS}), resident {} after", resident());
    assert!(kept <= POOL_KEEP_ARCS, "the pool holds {kept} arcs of room past the {POOL_KEEP_ARCS} it may keep");
}

/// **The one block a validator still pays whole**: the epoch boundary, where
/// decay rewrites the stake graph, every leaf salt changes and the audit's
/// delta is `All`.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn the_day_boundary_to_a_million_accounts() {
    println!("\n  {} — the epoch-crossing block, ms", load_average());
    println!("  {:>9}  {:>12} {:>12} {:>12}", "accounts", "begin_block", "root (full)", "audit");
    for n in [20_000usize, 100_000, 300_000, 1_000_000] {
        let mut st = islands(1, n);
        st.begin_block(1_000);
        let mut cache = AuditCache::default();
        audit_with_cache(&mut st, &mut cache).expect("legal");
        let e0 = st.epoch;
        let t0 = Instant::now();
        st.begin_block(1_000 + edet_kernel::constants::EPOCH_SECS);
        let crank = t0.elapsed().as_secs_f64() * 1e3;
        assert_eq!(st.epoch, e0 + 1, "the measured block must cross an epoch");
        let t0 = Instant::now();
        edet_state::root::state_root(&st).expect("root");
        let root = t0.elapsed().as_secs_f64() * 1e3;
        let t0 = Instant::now();
        audit_with_cache(&mut st, &mut cache).expect("legal");
        let audit = t0.elapsed().as_secs_f64() * 1e3;
        println!("  {n:>9}  {crank:>12.1} {root:>12.1} {audit:>12.1}   {}", resident());
    }
    println!();
}

/// The buyers of one block of `trade_and_block`'s trades into a community of
/// `s`: `count` of them, the `r`th `u + arm + r * deg`, as its arms pick
/// theirs (`arm` 0 covered, 1 past capacity).
fn block_buyers(s: usize, arm: usize, count: usize) -> Vec<MemberId> {
    let (u, deg) = ((s / 100).max(1), 8);
    (0..count).map(|r| (u + arm + (r * deg) % (s - u)) as MemberId).collect()
}

/// A block of `sale`'s trades applied as the commit applies one
/// (`apply_block_to`): `begin_block` at the block's time, then every envelope
/// through `apply_with_cache` at that time, in order. Each buyer buys `amount`
/// of member 0 on thirty epochs, on an envelope signed at the epoch the block
/// opens on. The milliseconds `begin_block` took, and those each trade took.
fn apply_block(
    st: &mut State,
    gate: &mut edet_state::bond::GateCache,
    time: u64,
    buyers: &[MemberId],
    amount: f64,
    first_id: u64,
) -> (f64, Vec<f64>) {
    use edet_state::tx::Tx;
    use edet_state::types::Party;
    let (not_after, first_row) = (st.epoch + 5, st.next_contract);
    let t0 = Instant::now();
    st.begin_block(time);
    let begin = t0.elapsed().as_secs_f64() * 1e3;
    let mut trades = Vec::with_capacity(buyers.len());
    for (i, &buyer) in buyers.iter().enumerate() {
        let mut tx_id = [0u8; 32];
        tx_id[..8].copy_from_slice(&(first_id + i as u64).to_be_bytes());
        let t0 = Instant::now();
        edet_state::apply_with_cache(
            st,
            Tx::Sale {
                seller: Party::Member(0),
                buyer: Party::Member(buyer),
                amount,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            tx_id,
            not_after,
            &[seat_key(0), seat_key(buyer as usize)],
            time,
            gate,
        )
        .expect("a trade");
        trades.push(t0.elapsed().as_secs_f64() * 1e3);
    }
    assert_eq!(st.next_contract, first_row + buyers.len() as u64, "every trade booked its row");
    (begin, trades)
}

/// A block of covered trades committed as the replica commits one: applied
/// ([`apply_block`]), audited with the replica's cache, its root refreshed.
/// The milliseconds `begin_block`, the trades and the audit took.
fn commit_block(
    st: &mut State,
    cache: &mut AuditCache,
    gate: &mut edet_state::bond::GateCache,
    root: &mut edet_state::root::RootCache,
    time: u64,
    buyers: &[MemberId],
    first_id: u64,
) -> [f64; 3] {
    let (begin, trades) = apply_block(st, gate, time, buyers, 1.0, first_id);
    let t0 = Instant::now();
    audit_with_cache(st, cache).expect("a committed block is a legal one");
    let audit = t0.elapsed().as_secs_f64() * 1e3;
    root.refresh(st).expect("root");
    [begin, trades.iter().sum(), audit]
}

/// The least of `xs`, its median, and its most.
fn least_median_most(xs: &[f64]) -> (f64, f64, f64) {
    let mut v = xs.to_vec();
    v.sort_by(f64::total_cmp);
    let n = v.len();
    let median = if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 };
    (v[0], median, v[n - 1])
}

/// A block the dry-run probe applies on a copy: its name, whether it crosses
/// a day, and the arm and amount of its trades, where it carries any.
#[derive(Clone, Copy)]
struct DryBlock {
    name: &'static str,
    crosses: bool,
    trades: Option<(usize, f64)>,
}

/// Milliseconds at the precision their size carries.
fn fig(ms: f64) -> String {
    match ms {
        x if x >= 100.0 => format!("{x:.0}"),
        x if x >= 10.0 => format!("{x:.1}"),
        x if x >= 1.0 => format!("{x:.2}"),
        x => format!("{x:.3}"),
    }
}

/// **What a proposer's dry run costs on an exact copy of the ledger it
/// holds.** The copy is of the state and of the two caches the commit carries
/// across blocks: the audit's, without which the audit on the copy cannot
/// trust the journals' record and reads the whole state (`audit_with_cache`),
/// and the write gate's. On the copy, the block as the commit applies it
/// ([`apply_block`]), then the audit as the commit runs it. The shape is
/// `one_ledger_to_a_million_accounts`'s connected community, held as a
/// running validator holds it: its first block, its first day and one block
/// of 512 covered trades, each committed with the caches and root it keeps.
///
/// Four blocks, each on a copy of its own and interleaved: 512 covered trades
/// and 512 trades past capacity (`trade_and_block`'s first two arms, a buyer
/// each) inside the epoch, where the audit reads the rows the block wrote; the
/// next day's boundary with no envelope, where the sweep runs and the audit
/// reads the whole state; and that boundary carrying the 512 covered trades.
/// The total is the copy, the caches, `begin_block`, the trades and the audit;
/// beside it the copy's drop, every repetition's total in its order, a trade's
/// first, mean and slowest, and the resident set before the first copy, with
/// it alive, after it is dropped and at its most, a dry run's own networks
/// included. Seven repetitions, and three of a block whose first took more
/// than a minute. The first copy a process takes grows its heap, which the
/// later ones reuse, so the first repetition is the cold one. The chain's
/// first day stamps every row the climb left at epoch 0 (`State::begin_block`),
/// which no later day does: it is the setup's, one sample, printed apart.
///
/// `EDET_COST_ACCOUNTS`, a list of account counts, runs those sizes alone,
/// so that a size whose repetitions disagree is run again by itself.
///
/// Not here, because the state crate cannot run them: each envelope's id and
/// outcome (`apply_block_to`), and the lock the copy is taken under. Quote the
/// ROW, with its load average.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn a_proposers_dry_run_on_an_exact_copy_to_a_million_accounts() {
    use edet_kernel::constants::{EPOCH_OFFSET_SECS, EPOCH_SECS};
    use edet_state::bond::GateCache;
    use edet_state::root::RootCache;
    // `block::MAX_TXS_PER_BLOCK`: the most a block carries.
    const BLOCK: usize = 512;
    const REPS: usize = 7;
    // A block whose first repetition took longer than `LONG_MS` is repeated
    // `LONG_REPS` times in all.
    const LONG_MS: f64 = 60_000.0;
    const LONG_REPS: usize = 3;
    const PARTS: [&str; 7] = ["copy state", "copy caches", "begin_block", "trades", "audit", "total", "drop"];
    let blocks = [
        DryBlock { name: "512 covered", crosses: false, trades: Some((0, 1.0)) },
        DryBlock { name: "512 past capacity", crosses: false, trades: Some((1, 1_000_000_000.0)) },
        DryBlock { name: "boundary", crosses: true, trades: None },
        DryBlock { name: "boundary, 512 covered", crosses: true, trades: Some((0, 1.0)) },
    ];
    let sizes: Vec<usize> = std::env::var("EDET_COST_ACCOUNTS").map_or_else(
        |_| vec![10_000, 100_000, 300_000, 1_000_000],
        |v| {
            v.split(',')
                .map(|n| n.trim().parse().expect("EDET_COST_ACCOUNTS is a list of account counts"))
                .collect()
        },
    );
    let mut table = Vec::new();
    for s in sizes {
        let load = load_average();
        let built = Instant::now();
        let mut st = islands(1, s);
        let (mut cache, mut gate, mut root) = (AuditCache::default(), GateCache::default(), RootCache::default());
        commit_block(&mut st, &mut cache, &mut gate, &mut root, 1_000, &[], 0);
        let day = 1_000 + EPOCH_SECS + EPOCH_OFFSET_SECS;
        let first_day = commit_block(&mut st, &mut cache, &mut gate, &mut root, day, &[], 0);
        assert_eq!(st.epoch, 1, "the setup crosses the chain's first day");
        let parent = commit_block(&mut st, &mut cache, &mut gate, &mut root, day + 5, &block_buyers(s, 2, BLOCK), 1);
        let built = built.elapsed().as_secs_f64();
        let (inside, next_day) = (day + 10, day + EPOCH_SECS);
        let before_mb = resident_mb().unwrap_or(0);
        let (mut with_mb, mut after_mb, mut peak_mb, mut covered_in_part) = (None, None, 0u64, 0usize);
        let mut times: Vec<Vec<[f64; 7]>> = vec![Vec::new(); blocks.len()];
        // Each repetition's first trade and slowest.
        let mut trade_ends: Vec<Vec<(f64, f64)>> = vec![Vec::new(); blocks.len()];
        for rep in 0..REPS {
            for (b, &DryBlock { crosses, trades, .. }) in blocks.iter().enumerate() {
                if rep >= LONG_REPS && times[b][0][5] > LONG_MS {
                    continue;
                }
                let (buyers, amount) = trades.map_or((Vec::new(), 1.0), |(arm, a)| (block_buyers(s, arm, BLOCK), a));
                let past = matches!(trades, Some((1, _)));
                let t0 = Instant::now();
                let mut copy = st.clone();
                let copied = t0.elapsed().as_secs_f64() * 1e3;
                with_mb = with_mb.or_else(resident_mb);
                let t0 = Instant::now();
                let (mut audit_copy, mut gate_copy) = (cache.clone(), gate.clone());
                let caches = t0.elapsed().as_secs_f64() * 1e3;
                let (full, first_row) = (audit_copy.full_audits(), copy.next_contract);
                let time = if crosses { next_day } else { inside };
                let (begin, each) = apply_block(&mut copy, &mut gate_copy, time, &buyers, amount, 1_000_000);
                let traded = if each.is_empty() { 0.0 } else { each.iter().sum() };
                if let Some(&first) = each.first() {
                    trade_ends[b].push((first, each.iter().copied().fold(0.0, f64::max)));
                }
                assert_eq!(
                    copy.epoch,
                    st.epoch + u64::from(crosses),
                    "the boundary blocks cross a day, the others none"
                );
                let t0 = Instant::now();
                audit_with_cache(&mut copy, &mut audit_copy).expect("the dry run's block is a legal one");
                let audited = t0.elapsed().as_secs_f64() * 1e3;
                assert_eq!(
                    audit_copy.full_audits(),
                    full + u64::from(crosses),
                    "the copied cache reads the block's rows inside a day, and the boundary whole"
                );
                for id in first_row..copy.next_contract {
                    let c = &copy.contracts[&id];
                    if past {
                        assert!(c.uncovered > 0, "a trade past capacity books an uncovered part");
                        covered_in_part += usize::from(rep == 0 && c.covered);
                    } else {
                        assert!(c.covered && c.uncovered == 0, "a covered trade is covered whole");
                    }
                }
                peak_mb = peak_mb.max(resident_mb().unwrap_or(0));
                let t0 = Instant::now();
                drop((copy, audit_copy, gate_copy));
                let dropped = t0.elapsed().as_secs_f64() * 1e3;
                after_mb = after_mb.or_else(resident_mb);
                times[b].push([
                    copied,
                    caches,
                    begin,
                    traded,
                    audited,
                    copied + caches + begin + traded + audited,
                    dropped,
                ]);
            }
        }
        // The copies left the ledger and its caches as they found them: the
        // next audit still reads the delta.
        let full = cache.full_audits();
        audit_with_cache(&mut st, &mut cache).expect("legal");
        assert_eq!(cache.full_audits(), full, "a dry run on a copy leaves the replica's audit on its delta path");

        println!(
            "\n  {load} -> {} — {s} accounts, {} stakes, set up in {built:.0} s; ms, least / median",
            load_average(),
            st.edges.len()
        );
        print!("  {:<22}", "block");
        for part in PARTS {
            print!(" {part:>17}");
        }
        println!("  {:>12}", "most / least");
        let mut cells = Vec::new();
        for (b, &DryBlock { name, .. }) in blocks.iter().enumerate() {
            print!("  {name:<22}");
            for p in 0..PARTS.len() {
                let (least, median, _) = least_median_most(&times[b].iter().map(|t| t[p]).collect::<Vec<_>>());
                print!(" {:>17}", format!("{} / {}", fig(least), fig(median)));
            }
            let totals: Vec<f64> = times[b].iter().map(|t| t[5]).collect();
            let (least, median, most) = least_median_most(&totals);
            println!("  {:>11.2}x", most / least);
            cells.push(format!("{} / {}", fig(least), fig(median)));
            print!(
                "  {:<22} {} repetitions, totals {}",
                "",
                totals.len(),
                totals.iter().map(|&t| fig(t)).collect::<Vec<_>>().join(", ")
            );
            if !trade_ends[b].is_empty() {
                let first = least_median_most(&trade_ends[b].iter().map(|e| e.0).collect::<Vec<_>>());
                let slowest = least_median_most(&trade_ends[b].iter().map(|e| e.1).collect::<Vec<_>>());
                let mean = least_median_most(&times[b].iter().map(|t| t[3] / BLOCK as f64).collect::<Vec<_>>());
                print!(
                    "; a trade, least / median: first {} / {}, mean {} / {}, slowest {} / {}",
                    fig(first.0),
                    fig(first.1),
                    fig(mean.0),
                    fig(mean.1),
                    fig(slowest.0),
                    fig(slowest.1)
                );
            }
            println!();
        }
        let column = |p: usize| {
            let (least, median, _) = least_median_most(&times.iter().flatten().map(|t| t[p]).collect::<Vec<_>>());
            format!("{} / {}", fig(least), fig(median))
        };
        let (state_copy, caches_copy) = (column(0), column(1));
        let (with_mb, after_mb) = (with_mb.unwrap_or(0), after_mb.unwrap_or(0));
        println!(
            "  past capacity: {covered_in_part} of {BLOCK} covered in part; resident {before_mb} MB before the first \
             copy, {with_mb} MB with it alive, {after_mb} MB after it is dropped, {peak_mb} MB at the most"
        );
        println!(
            "  setup, one sample each: the chain's first day, begin_block {} and audit {}; the parent's {BLOCK} covered \
             trades {} and audit {}",
            fig(first_day[0]),
            fig(first_day[2]),
            fig(parent[1]),
            fig(parent[2])
        );
        table.push(format!(
            "  | {s} | {load} | {state_copy} | {caches_copy} | {} | {before_mb} / {with_mb} / {after_mb} |",
            cells.join(" | ")
        ));
    }
    println!("\n  ms, least / median; the copy over every block's repetitions; the blocks' totals, copy included");
    println!(
        "  | accounts | load | copy state | copy caches | {} | resident MB before / with / after |",
        blocks.map(|b| b.name).join(" | ")
    );
    for row in table {
        println!("{row}");
    }
    println!();
}

/// **The region build against the whole build, on one state**: a full cut and
/// a query limited to 1.00, into one account, and the build alone (a query
/// limited to nothing). Dense — one connected community, where the region is
/// the ledger and the query is handed to the whole build — and sparse, one
/// island of a hundred. Over the index a figure is read on a ball where one
/// settles it, so the two query columns over it say what a query pays there,
/// and the build columns what the region bounds.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn the_region_build_against_the_whole_on_one_state() {
    use edet_kernel::flow;
    println!("\n  {} — ms, least of five", load_average());
    println!(
        "  {:>16}  {:>10} {:>10}  {:>10} {:>10}  {:>11} {:>12}",
        "shape", "cut whole", "cut region", "lim whole", "lim region", "build whole", "build region"
    );
    for (k, s) in [(1usize, 100_000usize), (1, 1_000_000), (100, 10_000)] {
        let st = islands(k, s);
        assert!(st.edges.is_indexed());
        let seeds: Vec<(usize, u64)> = st.seed_members.iter().map(|(&i, &v)| (i as usize, v)).collect();
        let (n, target) = (st.next_member as usize, s / 100 + 5);
        let run = |g: flow::Graph<'_>, limit: u64| {
            let mut best = f64::MAX;
            for _ in 0..5 {
                let t0 = Instant::now();
                std::hint::black_box(flow::capacity(g, &st.reserved, &st.committed, &seeds, &[target], n, limit));
                best = best.min(t0.elapsed().as_secs_f64() * 1e3);
            }
            best
        };
        let whole = flow::Graph::whole(&st.edges);
        let (cw, cr) = (run(whole, u64::MAX), run(st.edges.graph(), u64::MAX));
        let (lw, lr) = (run(whole, 100), run(st.edges.graph(), 100));
        let (bw, br) = (run(whole, 0), run(st.edges.graph(), 0));
        let shape = if k == 1 { format!("{s} connected") } else { format!("{k} x {s}") };
        println!("  {shape:>16}  {cw:>10.1} {cr:>10.1}  {lw:>10.1} {lr:>10.1}  {bw:>11.1} {br:>12.1}");
    }
    println!();
}

/// A row `debtor` owes, of `owed`'s kind, for the harness's book: nothing
/// holds it, since what is measured is what READS the book.
fn book_row(st: &mut State, debtor: MemberId, creditor: MemberId, amount: u64, owed: edet_state::types::Owed) {
    let id = st.next_contract;
    st.next_contract += 1;
    st.contracts.insert(
        id,
        Contract {
            id,
            debtor,
            creditor,
            outstanding: amount,
            original: amount,
            maturity_epoch: 1_000,
            status: ContractStatus::Active,
            created_epoch: 0,
            accepted_epoch: 0,
            owed,
            covered: false,
            uncovered: amount,
            held: Default::default(),
            pooled: 0,
            sources: Vec::new(),
            arb: None,
            arb_attestations: Default::default(),
            arb_awarded: false,
            arb_award: 0,
            guarantor: None,
            lent: 0,
            send: None,
        },
    );
    if let Some(m) = st.members.get_mut(&debtor) {
        m.debt_out += amount;
    }
}

/// **A trade reads its parties' rows, never the book.** One connected ledger,
/// its trades as `trade_and_block` makes them, and beside them a million rows
/// owed by members the trade never names. A trade by a supporter whose sixty-
/// four beneficiaries each owe the community stakes each once, with one
/// capacity query for its one payer.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn a_trade_reads_its_parties_rows_and_never_the_book() {
    use edet_state::tx::Tx;
    use edet_state::types::{Owed, Party};
    let key = |i: usize| -> Key {
        let mut k = [0u8; 32];
        k[0..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
        k
    };
    println!("\n  {} — ms, least of five", load_average());
    println!("  {:>9} {:>10}  {:>12} {:>16}", "accounts", "book rows", "covered trade", "64 beneficiaries");
    for (n, rows) in [(20_000usize, 0usize), (20_000, 1_000_000), (100_000, 0), (100_000, 1_000_000)] {
        let u = n / 100;
        let mut st = islands(1, n);
        for i in 0..rows {
            let d = (3 * n / 4 + i % (n / 4 - 1)) as MemberId;
            book_row(&mut st, d, d + 1, 100, Owed::Creditor);
        }
        let (seller, beneficiaries) = ((u + 11) as MemberId, (0..64).map(|j| (u + 100 + j) as MemberId));
        let listed: Vec<(MemberId, f64)> = beneficiaries.map(|b| (b, 1.0 / 128.0)).collect();
        st.begin_block(1_000);
        let mut gate = edet_state::bond::GateCache::default();
        let mut id = 0u64;
        let mut best = [f64::MAX; 2];
        for (arm, best) in best.iter_mut().enumerate() {
            if arm == 1 {
                for &(b, _) in &listed {
                    book_row(&mut st, b, b, 1_000_000, Owed::Community);
                }
                st.members.get_mut(&seller).expect("seller").beneficiaries = listed.iter().copied().collect();
            }
            for r in 0..5u64 {
                let buyer = (u + 20) as MemberId + r + 5 * arm as u64;
                id += 1;
                let mut tx_id = [0u8; 32];
                tx_id[..8].copy_from_slice(&id.to_be_bytes());
                let not_after = st.epoch + 5;
                let t0 = Instant::now();
                edet_state::apply_with_cache(
                    &mut st,
                    Tx::Sale {
                        seller: Party::Member(seller),
                        buyer: Party::Member(buyer),
                        amount: 10.0,
                        maturity_epochs: 30,
                        arb: None,
                        offline: None,
                    },
                    tx_id,
                    not_after,
                    &[key(seller as usize), key(buyer as usize)],
                    1_000,
                    &mut gate,
                )
                .expect("a trade");
                *best = best.min(t0.elapsed().as_secs_f64() * 1e3);
            }
        }
        println!("  {n:>9} {rows:>10}  {:>12.2} {:>16.2}", best[0], best[1]);
    }
    println!();
}

/// **A listing's run-down and the levy cost the day no capacity query.** The
/// epoch-crossing block of `the_day_boundary_to_a_million_accounts`, with half
/// the accounts holding negative debt and each listing one of the other half,
/// each of which owes the community a row as a leg is owed: the listings run
/// what they hold down into those rows, the stake it earns waits for the
/// holder's next signature, and the levy lends what they leave from every
/// holder in proportion. Against the same ledger holding none.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn the_day_boundary_with_every_holder_listing_a_beneficiary() {
    use edet_state::types::Owed;
    println!("\n  {} — the epoch-crossing block's begin_block, ms", load_average());
    println!("  {:>9}  {:>14} {:>22}", "accounts", "nobody holds", "half hold and list");
    for n in [20_000usize, 100_000, 300_000] {
        let mut times = [0.0f64; 2];
        for (arm, time) in times.iter_mut().enumerate() {
            let mut st = islands(1, n);
            let u = n / 100;
            if arm == 1 {
                let half = (n - u) / 2;
                for i in 0..half {
                    let (holder, owes) = ((u + i) as MemberId, (u + half + i) as MemberId);
                    book_row(&mut st, owes, owes, 10_000, Owed::Community);
                    let m = st.members.get_mut(&holder).expect("holder");
                    m.pos = 10_000;
                    m.pos_parts = vec![(60, 10_000)];
                    m.beneficiaries = std::iter::once((owes, 0.5)).collect();
                }
            }
            st.begin_block(1_000);
            let t0 = Instant::now();
            st.begin_block(1_000 + edet_kernel::constants::EPOCH_SECS);
            *time = t0.elapsed().as_secs_f64() * 1e3;
        }
        println!("  {n:>9}  {:>14.1} {:>22.1}", times[0], times[1]);
    }
    println!();
}

/// **A purchase from a seller listing a millionth reads its cover many times
/// over one build.** `sale.rs`'s bounded-search scene inside a connected
/// community: a shop owing its whole capacity on the pool lists a millionth to
/// a beneficiary owing more than any share of it, and its customer's only
/// cover runs through the shop's draw, so the release-first search takes its
/// four rounds and its halvings. The shop's creditor is backed by an ordinary
/// member as well as by its own seed member, so the customer's region is the
/// whole community and every build is the whole build. Timed is the whole
/// `Tx::Sale` — the search, the booking, the stakes — on a fresh copy of one
/// audited state each time, the least of five: the figure read A/B, in one
/// sitting, against a tree that builds the network for every reading.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn a_purchase_from_a_seller_listing_a_millionth() {
    use edet_state::tx::Tx;
    use edet_state::types::{Owed, Party};
    let key = |i: usize| -> Key {
        let mut k = [0u8; 32];
        k[0..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
        k
    };
    println!("\n  accounts      edges   one purchase   covered (minor)   load {}", load_average());
    for n in [20_000usize, 100_000] {
        let u = n / 100;
        let mut st = community(n, 8, u);
        let want = 10_000_000u64;
        let seed = st
            .add_seed_member(vec![key(n)], State::from_minor(want))
            .expect("the shop's seed member");
        let (creditor, shop, customer, z) = (
            st.new_account(vec![key(n + 1)]),
            st.new_account(vec![key(n + 2)]),
            st.new_account(vec![key(n + 3)]),
            st.new_account(vec![key(n + 4)]),
        );
        st.edges.insert((seed as usize, creditor as usize), want);
        st.edges.insert((u, creditor as usize), 10_000);
        st.edges.insert((creditor as usize, shop as usize), want);
        st.edges.insert((shop as usize, customer as usize), want);
        let taken = st.reserve_capacity_up_to_minor(shop, want).expect("the shop draws");
        assert_eq!(taken.amount(), want, "its whole capacity");
        let row = st.next_contract;
        book_row(&mut st, shop, creditor, want, Owed::Purchase);
        let c = st.contracts.get_mut(&row).expect("row");
        c.hold(taken);
        c.covered = true;
        c.uncovered = 0;
        // What the shop's purchase paid its seller, as negative debt: what is
        // owed to the community is held by somebody.
        let m = st.members.get_mut(&creditor).expect("creditor");
        m.pos = want;
        m.pos_parts = vec![(90, want)];
        st.members.get_mut(&shop).expect("shop").beneficiaries.insert(z, 1e-6);
        st.members.get_mut(&z).expect("beneficiary").supporters_of.insert(shop);
        book_row(&mut st, z, creditor, want, Owed::Creditor);
        st.begin_block(1_000);
        audit(&st).expect("the measured state is a legal one");

        let sale = Tx::Sale {
            seller: Party::Member(shop),
            buyer: Party::Member(customer),
            amount: State::from_minor(want),
            maturity_epochs: 30,
            arb: None,
            offline: None,
        };
        let (mut best, mut covered) = (f64::MAX, 0u64);
        for round in 0..5u8 {
            let mut probe = st.clone();
            let booked = probe.next_contract;
            let not_after = probe.epoch + 5;
            let t0 = Instant::now();
            edet_state::apply(&mut probe, sale.clone(), [round + 1; 32], not_after, &[key(n + 2), key(n + 3)], 1_000)
                .expect("the purchase");
            best = best.min(t0.elapsed().as_secs_f64() * 1e3);
            let c = &probe.contracts[&booked];
            covered = c.original - c.uncovered;
        }
        println!("{n:10}  {:9}   {best:9.1} ms   {covered:15}", st.edges.len());
    }
    println!();
}

/// **The ring sweep indexes the eligible hops once a boundary.** `m` defaulted
/// IOUs in a chain that closes no ring, and sixty-four rings of three booked
/// before them: one boundary nets every ring. What it costs is the boundary
/// (`begin_block` across one epoch), the sweep's other passes over the book
/// included; what the index buys is the difference.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn the_ring_sweep_reads_the_book_once() {
    use edet_state::types::Owed;
    println!("\n  {} — the boundary that nets 64 rings, ms", load_average());
    println!("  {:>9}  {:>10}", "rows", "boundary");
    for m in [10_000usize, 100_000] {
        let rings = edet_kernel::constants::NETTING_MAX_RINGS_PER_EPOCH;
        let members = 3 * rings + m + 1;
        let mut st = State::default();
        st.params.lapse = false;
        for i in 0..members {
            let mut k = [0u8; 32];
            k[0..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
            st.new_account(vec![k]);
        }
        for r in 0..rings {
            let b = (3 * r) as MemberId;
            for (d, c) in [(b, b + 1), (b + 1, b + 2), (b + 2, b)] {
                book_row(&mut st, d, c, 10_000, Owed::Creditor);
            }
        }
        for i in 0..m {
            let d = (3 * rings + i) as MemberId;
            book_row(&mut st, d, d + 1, 10_000, Owed::Creditor);
        }
        for c in st.contracts.values_mut() {
            c.status = ContractStatus::Expired;
        }
        st.begin_block(1_000);
        let e0 = st.epoch;
        let t0 = Instant::now();
        st.begin_block(1_000 + edet_kernel::constants::EPOCH_SECS);
        let took = t0.elapsed().as_secs_f64() * 1e3;
        assert_eq!(st.epoch, e0 + 1);
        let netted = st.contracts.values().filter(|c| c.status == ContractStatus::Cured).count();
        assert_eq!(netted, 3 * rings, "every ring netted");
        println!("  {m:>9}  {took:>10.1}");
    }
    println!();
}

/// A community of 200 behind two seed members, and beside it, when `clique`
/// holds, 500 keys staking every other at 10.00, joined by one stake of
/// 10.00 from the community's last account.
fn community_and_clique(clique: bool) -> State {
    let mut st = islands(1, 200);
    if clique {
        let base = st.next_member as usize;
        for i in 0..500usize {
            let mut k = [0u8; 32];
            k[0..8].copy_from_slice(&((base + i) as u64 + 1).to_be_bytes());
            st.new_account(vec![k]);
        }
        for a in base..base + 500 {
            for b in base..base + 500 {
                if a != b {
                    st.edges.insert((a, b), 1_000);
                }
            }
        }
        st.edges.insert((base - 1, base), 1_000);
    }
    st
}

/// **A clique joined by one stake prices no trade it cannot reach.** The
/// community alone, and beside the clique: an unrelated covered trade inside
/// the community (as `trade_and_block` makes one, least of five), a full
/// capacity of one of its shops, the whole audit, and the full root.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn a_clique_joined_by_one_stake_prices_no_trade_it_cannot_reach() {
    use edet_state::tx::Tx;
    use edet_state::types::Party;
    println!("\n  {} — ms, least of five", load_average());
    println!("  {:>16} {:>8}  {:>9} {:>11} {:>9} {:>9}", "shape", "edges", "trade", "capacity", "audit", "root");
    for clique in [false, true] {
        let mut st = community_and_clique(clique);
        st.begin_block(1_000);
        let key = |i: usize| -> Key {
            let mut k = [0u8; 32];
            k[0..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
            k
        };
        let mut gate = edet_state::bond::GateCache::default();
        let mut best = [f64::MAX; 4];
        for r in 0..5u64 {
            let debtor = 3 + r;
            let mut tx_id = [0u8; 32];
            tx_id[..8].copy_from_slice(&(r + 1).to_be_bytes());
            let not_after = st.epoch + 5;
            let before = st.next_contract;
            let t0 = Instant::now();
            edet_state::apply_with_cache(
                &mut st,
                Tx::Sale {
                    seller: Party::Member(0),
                    buyer: Party::Member(debtor),
                    amount: 1.0,
                    maturity_epochs: 30,
                    arb: None,
                    offline: None,
                },
                tx_id,
                not_after,
                &[key(0), key(debtor as usize)],
                1_000,
                &mut gate,
            )
            .expect("a trade");
            best[0] = best[0].min(t0.elapsed().as_secs_f64() * 1e3);
            assert!(st.contracts[&before].covered, "covered inside the community");
            let t0 = Instant::now();
            std::hint::black_box(st.capacity_of_minor(150));
            best[1] = best[1].min(t0.elapsed().as_secs_f64() * 1e3);
            let t0 = Instant::now();
            audit(&st).expect("legal");
            best[2] = best[2].min(t0.elapsed().as_secs_f64() * 1e3);
            let t0 = Instant::now();
            edet_state::root::state_root(&st).expect("root");
            best[3] = best[3].min(t0.elapsed().as_secs_f64() * 1e3);
        }
        let shape = if clique { "beside a clique" } else { "community alone" };
        println!(
            "  {shape:>16} {:>8}  {:>9.3} {:>11.3} {:>9.3} {:>9.3}",
            st.edges.len(),
            best[0],
            best[1],
            best[2],
            best[3]
        );
    }
    println!();
}

/// The ledger the hub probe is played on: a connected community of this many
/// accounts, a hundredth of them seed members.
const HUB_ACCOUNTS: usize = 40_000;

/// A ledger of [`HUB_ACCOUNTS`] accounts holding `rows` uncovered rows of
/// 100.00 each, owed by the ordinary accounts `u ..` and **to one creditor**
/// (`hub`, the account right after the debtors) or **to `rows` of them**, one
/// each (`!hub`, the accounts from there on): the same ledger, the same row
/// count, the same debtors, a book that is one account's wide or spread.
/// Returns the state, the id the first row took, and the first creditor.
fn hub_ledger(rows: usize, hub: bool) -> (State, u64, MemberId) {
    use edet_state::types::Owed;
    let u = HUB_ACCOUNTS / 100;
    let mut st = islands(1, HUB_ACCOUNTS);
    let first_row = st.next_contract;
    let first_creditor = (u + rows) as MemberId;
    for j in 0..rows {
        let creditor = if hub { first_creditor } else { first_creditor + j as MemberId };
        book_row(&mut st, (u + j) as MemberId, creditor, 10_000, Owed::Creditor);
    }
    (st, first_row, first_creditor)
}

/// One arm of the hub probe: a ledger, the warm caches a validator keeps for
/// it, and where its rows are.
struct HubArm {
    hub: bool,
    st: State,
    cache: AuditCache,
    gate: edet_state::bond::GateCache,
    first_row: u64,
    first_creditor: MemberId,
}

/// **A hub with ten thousand debtors costs what a spread book costs.** One
/// seller is owed a row by each of `rows` debtors (an IOU each, on the debtor's
/// own signature, `book_row`), against the same ledger with the same rows owed
/// to `rows` different sellers. The two states are built first and then played
/// ALTERNATELY, a trade on one and the same trade on the other, so that a box
/// whose load moves moves both arms' figures together. Timed, in ms:
///   - **a debtor buys from its creditor** (a covered purchase from the hub);
///   - **the hub buys from a debtor**, which nets the debtor's row to it (a
///     repayment, free);
///   - **the hub buys from a stranger** (a covered purchase BY the hub);
///   - **a stranger buys from a debtor**, whose receipt pays the debtor's row
///     owed to the hub (a payment to the hub through the payer's row);
///   - the commit-path audit after each, as a validator runs it;
///   - **the day boundary** (`begin_block` into the next epoch), once with the
///     rows not due and once with every row falling due at it, so that the
///     sweep marks `rows` defaults on one creditor against `rows` creditors.
///
/// Each trade is five, on different debtors and strangers; the figure is the
/// least of the five (the hub's account is the same five times, so its memos
/// are warm where the spread arm's five accounts are cold: a ratio under one
/// there is the cache and not the book) and the FIRST of the five, which is
/// cold on both. Reported as RATIOS, hub over spread, at three sizes of the
/// hub. **The claim is that the ratio does not grow with the rows**: a trade
/// reads its parties' rows through indexes kept inside the book
/// (`journal::Book`) and never the hub's whole book. A ratio that grows with
/// the hub (10,000 against 1,000 rows more than 3x) is printed as a FINDING.
/// What the test asserts is what the code decides, not the box: that each
/// trade did what it is said to do (the row it names was paid by the amount it
/// names, a purchase booked its row), that the audit holds on both ledgers,
/// and that the boundary crossed an epoch and marked the rows that fell due.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn a_hub_with_ten_thousand_debtors_costs_what_a_spread_book_costs() {
    use edet_state::tx::Tx;
    use edet_state::types::Party;
    let key = |i: usize| -> Key {
        let mut k = [0u8; 32];
        k[0..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
        k
    };
    let u = HUB_ACCOUNTS / 100;
    const KINDS: [&str; 4] =
        ["debtor buys from hub", "hub buys from debtor", "hub buys from stranger", "stranger buys from debtor"];
    const BOUNDARIES: [&str; 2] = ["day boundary, rows not due", "day boundary, every row due"];
    println!("\n  {} — ms; hub / spread, played alternately in one sitting", load_average());
    println!(
        "  {:>6}  {:<28} {:>9} {:>9} {:>7}  {:>9} {:>9} {:>7}  {:>9} {:>9} {:>7}",
        "rows", "trade", "least hub", "spread", "ratio", "cold hub", "spread", "ratio", "audit hub", "spread", "ratio"
    );
    // One row of ratios per line of the table: (least, cold, audit) per size.
    let mut ratios: Vec<Vec<(f64, f64, f64)>> = vec![Vec::new(); KINDS.len() + BOUNDARIES.len()];
    let sizes = [1_000usize, 4_000, 10_000];
    for &rows in &sizes {
        let mut arms: Vec<HubArm> = [true, false]
            .into_iter()
            .map(|hub| {
                let (mut st, first_row, first_creditor) = hub_ledger(rows, hub);
                assert_eq!(st.contracts.len(), rows, "{rows} rows are booked");
                st.begin_block(1_000);
                let mut cache = AuditCache::default();
                audit_with_cache(&mut st, &mut cache).expect("the booked ledger is a legal one");
                HubArm { hub, st, cache, gate: Default::default(), first_row, first_creditor }
            })
            .collect();

        // The day boundary, with the rows not due and with every row due at it,
        // each on a clone made outside the timer, the arms taking turns.
        let mut boundary = [[(f64::MAX, f64::MAX); 2]; 2];
        for (slot, due) in [(0usize, false), (1, true)] {
            for rep in 0..5usize {
                for pass in 0..2usize {
                    let arm = if rep % 2 == 0 { pass } else { 1 - pass };
                    let a = &arms[arm];
                    let mut fresh = a.st.clone();
                    if due {
                        let at = fresh.epoch;
                        for row in fresh.contracts.values_mut() {
                            row.maturity_epoch = at;
                        }
                    }
                    let mut warm = a.cache.clone();
                    let e0 = fresh.epoch;
                    let t0 = Instant::now();
                    fresh.begin_block(
                        1_000 + edet_kernel::constants::EPOCH_SECS + edet_kernel::constants::EPOCH_OFFSET_SECS,
                    );
                    let crossed = t0.elapsed().as_secs_f64() * 1e3;
                    assert_eq!(fresh.epoch, e0 + 1, "the measured block must cross an epoch");
                    let t0 = Instant::now();
                    audit_with_cache(&mut fresh, &mut warm).expect("legal after the boundary");
                    let audited = t0.elapsed().as_secs_f64() * 1e3;
                    let cell = &mut boundary[slot][arm];
                    *cell = (cell.0.min(crossed), cell.1.min(audited));
                    if due {
                        let marked = fresh.contracts.values().filter(|c| c.status == ContractStatus::Expired).count();
                        assert!(marked > 0, "the rows that fell due were marked: {marked} of {rows}");
                    }
                }
            }
        }

        // [kind][arm] -> (least apply, first apply, least audit)
        let mut best = [[(f64::MAX, f64::NAN, f64::MAX); 2]; 4];
        let mut id = 0u64;
        // The first trade a process plays builds the pooled scratch every later
        // one reuses, and would land on whichever arm went first: one trade
        // between two accounts nothing else touches, on each arm, before any is
        // timed.
        for a in arms.iter_mut() {
            let (seller, buyer) = (u + 3 * rows, u + 3 * rows + 1);
            id += 1;
            let mut tx_id = [0u8; 32];
            tx_id[..8].copy_from_slice(&id.to_be_bytes());
            let not_after = a.st.epoch + 5;
            edet_state::apply_with_cache(
                &mut a.st,
                Tx::Sale {
                    seller: Party::Member(seller as u64),
                    buyer: Party::Member(buyer as u64),
                    amount: 1.0,
                    maturity_epochs: 30,
                    arb: None,
                    offline: None,
                },
                tx_id,
                not_after,
                &[key(seller), key(buyer)],
                1_000,
                &mut a.gate,
            )
            .expect("a warm-up trade");
            audit_with_cache(&mut a.st, &mut a.cache).expect("legal");
        }
        for kind in 0..4usize {
            for r in 0..5usize {
                for pass in 0..2usize {
                    // The arms take the first place in turn.
                    let arm = if r % 2 == 0 { pass } else { 1 - pass };
                    let a = &mut arms[arm];
                    // A debtor, its creditor, and a stranger to both. The debtor is
                    // each kind's own, so that no kind leaves it a row due before
                    // its IOU, which a receipt pays first.
                    let j = 7 * r + 3 + 100 * kind;
                    let debtor = u + j;
                    // The hub buying from a stranger pays out of the balance its sales
                    // left it, and leaves some (an account emptied costs a write of its
                    // own); the spread arm's creditor must have one too, so it is one that
                    // sold in the first kind, and it buys for half what it holds.
                    let owner = if kind == 2 { 7 * r + 3 } else { j };
                    let creditor = if a.hub { a.first_creditor } else { a.first_creditor + owner as MemberId } as usize;
                    let stranger = u + 2 * rows + 10 + r + 5 * kind;
                    let (seller, buyer, amount) = match kind {
                        // The hub is paid five times, so it is paid a fifth: each creditor
                        // holds the same balance when it buys, which decides whether the
                        // write gate must read the graph to know it is established.
                        0 => (creditor, debtor, if a.hub { 2.0 } else { 10.0 }),
                        1 => (debtor, creditor, 5.0),
                        2 => (stranger, creditor, 5.0),
                        _ => (debtor, stranger, 10.0),
                    };
                    let row = a.first_row + j as u64;
                    let (owed, rows_before) = (a.st.contracts[&row].outstanding, a.st.contracts.len());
                    id += 1;
                    let mut tx_id = [0u8; 32];
                    tx_id[..8].copy_from_slice(&id.to_be_bytes());
                    let not_after = a.st.epoch + 5;
                    let t0 = Instant::now();
                    edet_state::apply_with_cache(
                        &mut a.st,
                        Tx::Sale {
                            seller: Party::Member(seller as u64),
                            buyer: Party::Member(buyer as u64),
                            amount,
                            maturity_epochs: 30,
                            arb: None,
                            offline: None,
                        },
                        tx_id,
                        not_after,
                        &[key(seller), key(buyer)],
                        1_000,
                        &mut a.gate,
                    )
                    .unwrap_or_else(|e| {
                        panic!("{} on the {} arm: {e:?}", KINDS[kind], if a.hub { "hub" } else { "spread" })
                    });
                    let applied = t0.elapsed().as_secs_f64() * 1e3;
                    // What the trade did, decided by the ledger.
                    let paid = owed - a.st.contracts[&row].outstanding;
                    match kind {
                        1 => assert_eq!(paid, State::to_minor(5.0), "the hub's purchase netted the debtor's row"),
                        3 => assert_eq!(paid, State::to_minor(10.0), "the debtor's receipt paid its row to the hub"),
                        _ => {
                            assert_eq!(paid, 0, "{} touches no row of the debtor's", KINDS[kind]);
                            assert_eq!(a.st.contracts.len(), rows_before + 1, "{} booked a row", KINDS[kind]);
                        }
                    }
                    let t0 = Instant::now();
                    audit_with_cache(&mut a.st, &mut a.cache).expect("legal");
                    let audited = t0.elapsed().as_secs_f64() * 1e3;
                    let cell = &mut best[kind][arm];
                    *cell = (cell.0.min(applied), if r == 0 { applied } else { cell.1 }, cell.2.min(audited));
                }
            }
        }
        let lines = KINDS
            .iter()
            .zip(best.iter().map(|b| [(b[0].0, b[0].1, b[0].2), (b[1].0, b[1].1, b[1].2)]))
            .chain(
                BOUNDARIES
                    .iter()
                    .zip(boundary.iter().map(|b| [(b[0].0, b[0].0, b[0].1), (b[1].0, b[1].0, b[1].1)])),
            );
        for (line, (name, [(hl, hc, ha), (sl, sc, sa)])) in lines.enumerate() {
            println!(
                "  {rows:>6}  {name:<28} {hl:>9.3} {sl:>9.3} {:>6.2}x  {hc:>9.3} {sc:>9.3} {:>6.2}x  {ha:>9.3} {sa:>9.3} {:>6.2}x",
                hl / sl,
                hc / sc,
                ha / sa
            );
            ratios[line].push((hl / sl, hc / sc, ha / sa));
        }
    }
    println!();
    println!("  how the ratio moves with the hub, {} rows to {} rows:", sizes[0], sizes[sizes.len() - 1]);
    for (name, r) in KINDS.iter().chain(BOUNDARIES.iter()).zip(&ratios) {
        let (first, last) = (r[0], r[r.len() - 1]);
        let growth = (last.0 / first.0, last.1 / first.1, last.2 / first.2);
        let verdict = if growth.0 > 3.0 || growth.1 > 3.0 || growth.2 > 3.0 {
            "  FINDING: the ratio grows with the hub"
        } else {
            ""
        };
        println!("  {name:<28} apply x{:.2}, cold x{:.2}, audit x{:.2}{verdict}", growth.0, growth.1, growth.2);
    }
    println!();
}

/// The account counts `EDET_COST_ACCOUNTS` names, a comma-separated list, or
/// `default`.
fn cost_sizes(default: &[usize]) -> Vec<usize> {
    std::env::var("EDET_COST_ACCOUNTS").map_or_else(
        |_| default.to_vec(),
        |v| {
            v.split(',')
                .map(|n| n.trim().parse().expect("EDET_COST_ACCOUNTS is a list of account counts"))
                .collect()
        },
    )
}

/// **The cover index against today's search, on the dry run's block past
/// capacity.** The town of `a_proposers_dry_run_on_an_exact_copy_to_a_million_accounts`,
/// then its 512 neighbours buying a billion each, one block. Before each
/// trade, on copies of the same four maps and adjacent in time: today's
/// searches (the buyer's `flow::Built`, its reading with nothing released,
/// and `flow::reserve_pooled_up_to` of what it read) and the index's (bringing
/// it in step, `flow::index::cover_figure_guided` and
/// `flow::index::reserve_pooled_guided`), each figure held equal; then the
/// trade itself, which takes the index's. Beside them: the index built from
/// nothing; its whole certificate; and the block's audit with the index
/// (the delta's certificate) against the same audit with none kept, on two
/// copies of the state the block leaves.
///
/// At a million the town is one connected ledger whose neighbours draw a
/// sliver of the seed; at 10,000 the block exhausts the town (every account
/// but the seed members unreached by its end), where each release and each
/// purchase flips most of the ledger's reachability: there the relabel's
/// budget drops the index or declines the search, and what is measured is
/// that the trades cost today's searches and the bounded overhead.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn the_cover_index_against_todays_search_on_a_block_past_capacity() {
    use edet_kernel::constants::{EPOCH_OFFSET_SECS, EPOCH_SECS};
    use edet_kernel::flow::{self, index, PoolMut};
    use edet_state::bond::GateCache;
    use edet_state::root::RootCache;
    use edet_state::tx::Tx;
    use edet_state::types::Party;
    const BLOCK: usize = 512;
    const ASK: u64 = 100_000_000_000;
    for s in cost_sizes(&[10_000, 100_000, 1_000_000]) {
        let load = load_average();
        let mut st = islands(1, s);
        let (mut cache, mut gate, mut root) = (AuditCache::default(), GateCache::default(), RootCache::default());
        commit_block(&mut st, &mut cache, &mut gate, &mut root, 1_000, &[], 0);
        let day = 1_000 + EPOCH_SECS + EPOCH_OFFSET_SECS;
        commit_block(&mut st, &mut cache, &mut gate, &mut root, day, &[], 0);
        commit_block(&mut st, &mut cache, &mut gate, &mut root, day + 5, &block_buyers(s, 2, BLOCK), 1);
        let n = st.flow_n();
        // The index from nothing, then its whole certificate.
        st.cover.forget();
        let t0 = Instant::now();
        assert!(st.rebuild_cover());
        let rebuild = t0.elapsed().as_secs_f64() * 1e3;
        let seeds = st.seed_available();
        let certify_whole = {
            let maps = index::Maps::new(st.edges.graph(), &st.reserved, &st.committed, &st.pool_reserved, &seeds)
                .expect("indexed");
            let t0 = Instant::now();
            st.cover.index().expect("kept").certify_whole(&maps, n).expect("exact");
            t0.elapsed().as_secs_f64() * 1e3
        };
        audit_with_cache(&mut st, &mut cache).expect("legal");
        let inside = day + 10;
        st.begin_block(inside);
        let not_after = st.epoch + 5;
        // Per trade: today's searches, the index's, the trade.
        let (mut today, mut guided, mut trade) = (Vec::new(), Vec::new(), Vec::new());
        let mut declined = 0usize;
        for (i, &buyer) in block_buyers(s, 1, BLOCK).iter().enumerate() {
            let b = buyer as usize;
            // Today's, on copies.
            let (mut r, mut c, mut pa, mut ps) =
                ((*st.reserved).clone(), st.committed.clone(), (*st.pool_reserved).clone(), st.pool_committed.clone());
            let t0 = Instant::now();
            let mut built = flow::Built::capacity_in(st.edges.graph(), (&r, &c), &pa, &seeds, &[b], n, false, ASK);
            let figure = built.residual_with_release(
                st.edges.graph(),
                &mut r,
                &mut c,
                PoolMut { arcs: &mut pa, seed: &mut ps },
                0,
                0,
                ASK,
            );
            let want = flow::reserve_pooled_up_to(
                st.edges.graph(),
                &mut r,
                &mut c,
                PoolMut { arcs: &mut pa, seed: &mut ps },
                &seeds,
                b,
                n,
                figure,
                false,
            );
            today.push(t0.elapsed().as_secs_f64() * 1e3);
            drop(built);
            // The index's, on fresh copies: in step first, as a search is.
            let (mut r, mut c, mut pa, mut ps) =
                ((*st.reserved).clone(), st.committed.clone(), (*st.pool_reserved).clone(), st.pool_committed.clone());
            let t0 = Instant::now();
            let kept = st.cover_index_in_step();
            let got = match st.cover.index().filter(|_| kept) {
                Some(ix) => match index::cover_figure_guided(
                    ix,
                    st.edges.graph(),
                    &mut r,
                    &mut c,
                    PoolMut { arcs: &mut pa, seed: &mut ps },
                    &seeds,
                    b,
                    n,
                    0,
                    0,
                    ASK,
                ) {
                    flow::Guided::Answered(f) => {
                        assert_eq!(f, figure, "the index reads today's figure");
                        match index::reserve_pooled_guided(
                            ix,
                            st.edges.graph(),
                            &mut r,
                            &mut c,
                            PoolMut { arcs: &mut pa, seed: &mut ps },
                            &seeds,
                            b,
                            n,
                            f,
                            1,
                        ) {
                            flow::Guided::Answered(shift) => Some(shift),
                            flow::Guided::Declined => None,
                        }
                    }
                    flow::Guided::Declined => None,
                },
                None => None,
            };
            guided.push(t0.elapsed().as_secs_f64() * 1e3);
            match got {
                Some(shift) => assert_eq!(shift, want, "the index reserves today's arcs"),
                None => declined += 1,
            }
            // The trade, which takes the index's searches where it answers.
            let mut tx_id = [0u8; 32];
            tx_id[..8].copy_from_slice(&(1_000_000 + i as u64).to_be_bytes());
            let t0 = Instant::now();
            edet_state::apply_with_cache(
                &mut st,
                Tx::Sale {
                    seller: Party::Member(0),
                    buyer: Party::Member(buyer),
                    amount: 1_000_000_000.0,
                    maturity_epochs: 30,
                    arb: None,
                    offline: None,
                },
                tx_id,
                not_after,
                &[seat_key(0), seat_key(b)],
                inside,
                &mut gate,
            )
            .expect("a trade");
            trade.push(t0.elapsed().as_secs_f64() * 1e3);
        }
        // The delta's certificate alone, over the keys the block wrote (the
        // root's channel, which no audit drains) and what moved; then the
        // block's audit as the commit runs it, the certificate inside.
        let kept = st.cover_index_in_step();
        let certify_delta = if kept {
            let mut arcs: std::collections::BTreeSet<(usize, usize)> = Default::default();
            for dirty in [st.edges.dirty(), st.reserved.dirty(), st.pool_reserved.dirty()] {
                if let edet_state::journal::Dirty::Keys(k) = dirty {
                    arcs.extend(k.iter().copied());
                }
            }
            let maps = index::Maps::new(st.edges.graph(), &st.reserved, &st.committed, &st.pool_reserved, &seeds)
                .expect("indexed");
            let (moved, _) = st.cover.since();
            let t0 = Instant::now();
            st.cover
                .index()
                .expect("kept")
                .certify_at(&maps, n, &arcs, moved)
                .expect("exact");
            Some((t0.elapsed().as_secs_f64() * 1e3, arcs.len(), moved.accounts.len()))
        } else {
            None
        };
        let t0 = Instant::now();
        audit_with_cache(&mut st, &mut cache).expect("legal, its index certified");
        let audit_with = t0.elapsed().as_secs_f64() * 1e3;
        root.refresh(&mut st).expect("root");
        // Then an ordinary block, 512 covered trades of 1.00, and its audit,
        // the index kept: the certificate where most blocks are.
        let (_, covered) = apply_block(&mut st, &mut gate, inside + 5, &block_buyers(s, 0, BLOCK), 1.0, 2_000_000);
        let kept_after = st.cover.present();
        let t0 = Instant::now();
        audit_with_cache(&mut st, &mut cache).expect("legal");
        let audit_covered = t0.elapsed().as_secs_f64() * 1e3;
        let counts = st.cover.counts();
        let row = |name: &str, xs: &[f64]| {
            let (least, median, most) = least_median_most(xs);
            println!(
                "    {name:<34} {:>10} {:>10} {:>10} | {:>12}",
                fig(least),
                fig(median),
                fig(most),
                fig(xs.iter().sum())
            );
        };
        println!(
            "\n  {load} -> {} — {s} accounts, {} stakes; the index built in {} ms, certified whole in {} ms",
            load_average(),
            st.edges.len(),
            fig(rebuild),
            fig(certify_whole)
        );
        println!("    {:<34} {:>10} {:>10} {:>10} | {:>12}", "ms a trade", "least", "median", "most", "block");
        row("today's searches", &today);
        row("the index's searches", &guided);
        row("the trade (the index's)", &trade);
        println!(
            "    the index declined {declined} of {BLOCK}; kept counts: {} builds, {} dropped unheard, {} dropped past the budget, {} answered, {} declined",
            counts.builds, counts.unheard, counts.overflows, counts.guided, counts.declined
        );
        match certify_delta {
            Some((ms, arcs, moved)) => println!(
                "    the delta's certificate: {} ms over {arcs} written keys and {moved} moved accounts; the block's audit with it {} ms",
                fig(ms),
                fig(audit_with)
            ),
            None => println!("    no index kept at the block's end; the block's audit {} ms", fig(audit_with)),
        }
        println!(
            "    then 512 covered trades: {} ms of trades, the index {}; their audit, certificate included, {} ms",
            fig(covered.iter().sum()),
            if kept_after { "kept" } else { "absent" },
            fig(audit_covered)
        );
    }
    println!();
}
