//! **The cover index, held to its definition through random histories.**
//!
//! Random communities driven through the one driver by purchases inside and
//! past capacity, repayments, stakes earned by round trips, defaults the epoch
//! crank writes, and day boundaries; after every step the kept index (where one
//! is kept) is held to a fresh pass over the maps, and the driver's two audits
//! hold it to its certificate. Every search the index answers in these runs is
//! held to today's by the kernel's own cross-check (`debug_assertions`), so a
//! difference in a `Shift`, a figure or a map panics where it happens.

mod common;

use common::{key, Chain, MATURITY};
use edet_kernel::flow::index::Maps;
use edet_state::tx::Tx;
use edet_state::types::{ContractStatus, MemberId, Party};

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n.max(1)
    }
}

/// Whether the kept index, if any, is a fresh pass over the maps as they
/// stand once the next sync has brought it in step.
fn kept_is_fresh(c: &mut Chain) -> Option<bool> {
    let seeds = c.st.seed_available();
    if !c.0.st.cover_index_in_step() {
        return None;
    }
    let st = &c.st;
    let maps = Maps::new(st.edges.graph(), &st.reserved, &st.committed, &st.pool_reserved, &seeds)?;
    Some(st.cover.index()?.first_difference(&maps, st.flow_n()).is_none())
}

fn sale(c: &mut Chain, seller: MemberId, buyer: MemberId, amount: f64, maturity: u64) {
    let _ = c.apply(
        Tx::Sale {
            seller: Party::Member(seller),
            buyer: Party::Member(buyer),
            amount,
            maturity_epochs: maturity,
            arb: None,
            offline: None,
        },
        &[key(seller as usize), key(buyer as usize)],
    );
}

/// **Every search the index answers is today's, and the kept index is a
/// fresh pass after every step**, over 96 random histories of 120 steps. The
/// runs must have the index answer readings and reservations by the
/// hundred, rebuild it, and drop it for writes it did not hear (the day
/// boundary's decay), or they say nothing.
///
/// Mutations that bite: skip the support pass of the relabel; let the keeper
/// use the index without bringing it in step; leave a written arc out of the
/// journal's index channel.
#[test]
fn the_index_is_todays_search_through_random_histories() {
    let seeds_count: u64 = std::env::var("EDET_INDEX_SEEDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(96);
    let (mut fresh, mut guided, mut builds, mut unheard) = (0usize, 0u64, 0u64, 0u64);
    for seed in 0..seeds_count {
        let mut rng = Rng(0x1DE5_C0FE_0000_0000 + seed * 0x9E37_79B9);
        let k = 2 + rng.below(3) as usize;
        let m = 16 + rng.below(24) as usize;
        let n = (k + m) as u64;
        let mut c = Chain::founded(k, m);
        // Standing to start from: round trips from the seed members out, and
        // between accounts.
        for _ in 0..3 * m {
            let (a, b) = (rng.below(n), k as u64 + rng.below(m as u64));
            if a != b && c.st.members.contains_key(&a) {
                let held = edet_state::state::State::from_minor(c.st.members[&b].pos);
                let id = c.st.next_contract;
                sale(&mut c, a, b, 50.0 + rng.below(400) as f64 + held, MATURITY);
                if c.st.contracts.get(&id).is_some_and(|r| r.debtor == b) {
                    let _ =
                        c.apply(Tx::repayment(b, a, 20.0 + rng.below(300) as f64), &[key(b as usize), key(a as usize)]);
                }
            }
        }
        assert!(c.0.st.rebuild_cover(), "the stakes keep their debtor-side index");
        for _ in 0..120 {
            let (a, b) = (rng.below(n), rng.below(n));
            match rng.below(8) {
                // A purchase inside what the buyer can carry, and one far past it.
                0 | 1 => sale(&mut c, a, b, 1.0 + rng.below(200) as f64, MATURITY),
                2 | 3 => sale(&mut c, a, b, 1_000_000.0, MATURITY),
                // A repayment of a live row, in part.
                4 => {
                    let live: Vec<_> =
                        c.st.contracts
                            .values()
                            .filter(|r| r.status == ContractStatus::Active)
                            .map(|r| (r.debtor, r.creditor))
                            .collect();
                    if let Some(&(d, cr)) = live.get(rng.below(live.len() as u64) as usize) {
                        let _ = c.apply(
                            Tx::repayment(d, cr, 1.0 + rng.below(300) as f64),
                            &[key(d as usize), key(cr as usize)],
                        );
                    }
                }
                // A round trip that stakes.
                5 => {
                    if a != b {
                        let id = c.st.next_contract;
                        sale(&mut c, a, b, 30.0 + rng.below(200) as f64, MATURITY);
                        if c.st.contracts.get(&id).is_some_and(|r| r.debtor == b) {
                            let _ = c.apply(Tx::repayment(b, a, 30.0), &[key(b as usize), key(a as usize)]);
                        }
                    }
                }
                // The chain runs a day, or a term: decay, the sweep, defaults.
                6 => {
                    let e = c.st.epoch;
                    c.goto(e + 1);
                }
                _ => {
                    let e = c.st.epoch;
                    c.goto(e + 1 + rng.below(MATURITY + 5));
                }
            }
            if let Some(exact) = kept_is_fresh(&mut c) {
                assert!(exact, "seed {seed}: the kept index is a fresh pass");
                fresh += 1;
            }
            if !c.st.cover.present() && rng.below(4) == 0 {
                c.0.st.rebuild_cover();
            }
        }
        let counts = c.st.cover.counts();
        guided += counts.guided;
        builds += counts.builds;
        unheard += counts.unheard;
    }
    println!("fresh passes held {fresh}, guided answers {guided}, builds {builds}, dropped unheard {unheard}");
    assert!(
        fresh > 2_000 && guided > 300 && builds > 100 && unheard > 50,
        "fresh {fresh}, guided {guided}, builds {builds}, unheard {unheard}"
    );
}
