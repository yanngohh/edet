//! **What one default lands on one stake**, read off the ledger by
//! `edet-swarm fraction`: the reading the stake fraction bounds
//! (`ParamKey::StakeFraction`), what a seed member's seed reaches through any
//! one payee.

use std::collections::BTreeSet;

use edet_state::state::State;
use edet_state::types::*;

/// Read after every boundary and at the end of every tick: each piece a seed
/// member holds for a default (`Member.legs`) is read once, when it first
/// appears, and its hold says which of the seed member's first-hop stakes
/// carried it.
#[derive(Clone, Debug, Default)]
pub struct LossWatch {
    seen: BTreeSet<ContractId>,
    /// The largest amount one first-hop stake (seed member to payee) carried
    /// in one default, in millionths of that seed member's declaration.
    pub max_arc_ppm: u64,
}

fn ppm(a: u64, of: u64) -> u64 {
    if of == 0 {
        0
    } else {
        ((a as u128 * 1_000_000) / of as u128) as u64
    }
}

impl LossWatch {
    pub fn observe(&mut self, st: &State) {
        for m in st.members.values() {
            for &(_, piece) in &m.legs {
                if !self.seen.insert(piece) {
                    continue;
                }
                let Some(c) = st.contracts.get(&piece) else { continue };
                let u = c.creditor;
                let Some(&seed) = st.seed_members.get(&u) else { continue };
                for &((from, _), a) in &c.held.edges {
                    if from as MemberId == u {
                        self.max_arc_ppm = self.max_arc_ppm.max(ppm(a, seed));
                    }
                }
            }
        }
    }
}
