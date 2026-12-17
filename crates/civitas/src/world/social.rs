//! **Who knows whom.**
//!
//! A town is not a market of strangers drawn evenly: people buy from the same
//! few they have always bought from, and the person they have never met is the
//! one they have no reason to trust. Without that distinction a run cannot say
//! anything about the thing the ledger is for — **a covered claim is how
//! you take the paper of somebody you have no reason to trust**, and a world
//! where everybody is equally a stranger, equally visible and equally scored
//! never puts anybody to that choice.
//!
//! The graph is seeded and built once from the cards: a ring of nearest
//! neighbours, a share of its edges rewired to somebody across the town, and a
//! degree per person that says what their card is like — a stallholder knows
//! the market, a teenager knows four people. It then GROWS: a trade that
//! completes writes an edge, and so does an introduction, so that dealing with
//! a stranger is what stops them being one.
//!
//! **Some of the people a person knows, they trust**: a long acquaintance,
//! drawn on the first day, or somebody they have dealt with often enough
//! since (`trust_after_dealings`). It is the person's own memory, and the
//! only thing their note says of it is who among the day's people they know
//! and trust; what the wallet shows of anybody is still the ledger's.
//!
//! Nothing here is on the ledger, and the ledger cannot see it. It decides who
//! a person's day brings them, whether that trade goes on credit or in cash,
//! and what their note calls that person; every refusal is still the ledger's
//! own.

use std::collections::{BTreeMap, BTreeSet};

use edet_swarm::rng::{mix, Rng};

use crate::config::SocialConfig;
use crate::streams;
use crate::world::economy::{Terms, PPM};

/// The acquaintance graph. Absent from a configuration there is none, and a
/// town where nobody is a stranger is the town every run without one lives in.
#[derive(Clone, Debug, Default)]
pub struct Social {
    /// One sorted set of acquaintances per person, symmetric by construction.
    knows: Vec<BTreeSet<usize>>,
    /// The acquaintances each person trusts, a subset of `knows`, symmetric.
    trusts: Vec<BTreeSet<usize>>,
    /// How many times each pair, lower index first, has dealt.
    dealings: BTreeMap<(usize, usize), u32>,
    /// The pairs, lower index first, who met by dealing: strangers until
    /// their first trade, whose trades grow with their dealings
    /// (`SocialConfig::stranger_size_pct`).
    met_by_dealing: BTreeSet<(usize, usize)>,
    /// How many dealings make two people trust each other; zero is never.
    trust_after: u32,
    /// Whether trust is a relation of this town at all.
    trust_on: bool,
    on: bool,
}

impl Social {
    /// No graph at all: everybody knows everybody, which is what a world with
    /// no acquaintance in it amounts to.
    pub fn none() -> Self {
        Social::default()
    }

    /// Build the town's acquaintances from its cards. `degree_of` says how
    /// many people a person of that card knows; the ring gives everybody at
    /// least their share of near neighbours and `rewire_ppm` of those edges go
    /// to somebody drawn from the whole town instead, which is what makes a
    /// town small-world rather than a circle.
    ///
    /// Which of those acquaintances are long ones is drawn after, edge by
    /// edge in person order, from a stream of its own (`streams::TRUST`): the
    /// graph is the same graph whatever `trusted_ppm` says, and with it at
    /// zero nothing is drawn.
    pub fn found(cfg: &SocialConfig, world_seed: u64, cards: &[String]) -> Self {
        if cfg.knows_mean == 0 {
            return Social::none();
        }
        let n = cards.len();
        let mut town = Social {
            knows: vec![BTreeSet::new(); n],
            trusts: vec![BTreeSet::new(); n],
            dealings: BTreeMap::new(),
            met_by_dealing: BTreeSet::new(),
            trust_after: cfg.trust_after_dealings,
            trust_on: cfg.trusted_ppm > 0 || cfg.trust_after_dealings > 0,
            on: true,
        };
        if n < 2 {
            return town;
        }
        let knows = &mut town.knows;
        let mut rng = Rng::seeded(mix(world_seed, streams::SOCIAL));
        for i in 0..n {
            let want = cfg.degree_of(&cards[i]) as usize;
            // Half the degree forward on the ring: the other half arrives from
            // the people behind, since every edge is written both ways.
            for k in 1..=(want.div_ceil(2)).min(n.saturating_sub(1)) {
                let mut j = (i + k) % n;
                if rng.below(1_000_000) < cfg.rewire_ppm {
                    // Anybody but themselves, drawn evenly.
                    let mut r = rng.below(n as u64 - 1) as usize;
                    if r >= i {
                        r += 1;
                    }
                    j = r;
                }
                if j != i {
                    knows[i].insert(j);
                    knows[j].insert(i);
                }
            }
        }
        if cfg.trusted_ppm > 0 {
            let mut rng = Rng::seeded(mix(world_seed, streams::TRUST));
            for i in 0..n {
                let later: Vec<usize> = town.knows[i].range(i + 1..).copied().collect();
                for j in later {
                    if rng.below(PPM) < cfg.trusted_ppm {
                        town.trusts[i].insert(j);
                        town.trusts[j].insert(i);
                    }
                }
            }
        }
        town
    }

    /// Whether the graph decides anything at all.
    pub fn on(&self) -> bool {
        self.on
    }

    /// Whether some of the people a person knows are people they trust.
    pub fn trust_on(&self) -> bool {
        self.on && self.trust_on
    }

    /// A person joining the town knowing nobody.
    pub fn grow(&mut self) {
        if self.on {
            self.knows.push(BTreeSet::new());
            self.trusts.push(BTreeSet::new());
        }
    }

    /// Two people have now met, which is what stops somebody being a
    /// stranger. Idempotent, and symmetric.
    pub fn meet(&mut self, a: usize, b: usize) {
        if !self.on || a == b {
            return;
        }
        let need = a.max(b) + 1;
        if self.knows.len() < need {
            self.knows.resize(need, BTreeSet::new());
        }
        if self.trusts.len() < need {
            self.trusts.resize(need, BTreeSet::new());
        }
        self.knows[a].insert(b);
        self.knows[b].insert(a);
    }

    /// Two people have traded on the ledger: they know each other now, and
    /// where trust is earned by dealing, one dealing more is counted towards
    /// it. Symmetric.
    pub fn deal(&mut self, a: usize, b: usize) {
        if !self.on || a == b {
            return;
        }
        if !self.knows(a, b) {
            self.met_by_dealing.insert((a.min(b), a.max(b)));
        }
        self.meet(a, b);
        if !self.trust_on || self.trust_after == 0 {
            return;
        }
        let n = self.dealings.entry((a.min(b), a.max(b))).or_insert(0);
        *n = n.saturating_add(1);
        if *n >= self.trust_after {
            self.trusts[a].insert(b);
            self.trusts[b].insert(a);
        }
    }

    /// One paid the other in cash. In a town where trust is a relation that
    /// is a dealing like a trade on the ledger; in one where it is not, cash
    /// introduces nobody, as it never has there.
    pub fn deal_in_cash(&mut self, a: usize, b: usize) {
        if self.trust_on() {
            self.deal(a, b);
        }
    }

    /// Whether `a` knows and trusts `b`. Nobody, where trust is no relation
    /// of the town.
    pub fn trusts(&self, a: usize, b: usize) -> bool {
        self.trust_on() && a != b && self.trusts.get(a).is_some_and(|s| s.contains(&b))
    }

    /// Whom `a` knows and trusts, in person order.
    pub fn trusted(&self, a: usize) -> Vec<usize> {
        match self.trust_on() {
            true => self.trusts.get(a).map(|s| s.iter().copied().collect()).unwrap_or_default(),
            false => Vec::new(),
        }
    }

    /// **How big, in percent of its band, a trade between `a` and `b` is
    /// drawn** (`SocialConfig::stranger_size_pct`): full between people who
    /// trust each other or knew each other before they dealt; between
    /// strangers the configured share, growing with each dealing to full at
    /// `trust_after_dealings`. Full where the setting is absent or the town
    /// has no graph.
    pub fn size_pct(&self, cfg: &SocialConfig, a: usize, b: usize) -> u64 {
        let Some(base) = cfg.stranger_size_pct.map(|p| p.min(100)) else { return 100 };
        if !self.on || a == b || self.trusts(a, b) {
            return 100;
        }
        let pair = (a.min(b), a.max(b));
        if self.knows(a, b) && !self.met_by_dealing.contains(&pair) {
            return 100;
        }
        let dealt = self.dealings.get(&pair).copied().unwrap_or(0) as u64;
        match self.trust_after {
            0 => base,
            n => (base + (100 - base) * dealt / n as u64).min(100),
        }
    }

    /// Whether `a` knows `b`. With no graph everybody does.
    pub fn knows(&self, a: usize, b: usize) -> bool {
        if !self.on {
            return true;
        }
        a == b || self.knows.get(a).is_some_and(|s| s.contains(&b))
    }

    /// Who `a` knows, in person order. Empty with no graph, where the question
    /// does not arise.
    pub fn neighbours(&self, a: usize) -> Vec<usize> {
        self.knows.get(a).map(|s| s.iter().copied().collect()).unwrap_or_default()
    }

    /// Somebody for `a` to trade with today: one of their acquaintances, or —
    /// with `strangers_ppm` — anybody in the town, which is the new customer
    /// nobody has met yet. `None` when the graph is on and this person knows
    /// nobody at all: a day brings them nothing, and that is the point.
    ///
    /// Only somebody `present` is drawn: who has not come to the town yet
    /// is nobody's acquaintance today. With everybody present the draw is the
    /// one it was without arrivals, from the same stream.
    pub fn partner(
        &self,
        cfg: &SocialConfig,
        rng: &mut Rng,
        a: usize,
        people: usize,
        present: &dyn Fn(usize) -> bool,
    ) -> Option<usize> {
        let others: Vec<usize> = (0..people).filter(|&j| j != a && present(j)).collect();
        if others.is_empty() {
            return None;
        }
        let anybody = |rng: &mut Rng| others[rng.below(others.len() as u64) as usize];
        if !self.on {
            return Some(anybody(rng));
        }
        // Drawn whatever the graph says, so the stream does not depend on how
        // many people anybody happens to know.
        let stranger = rng.below(1_000_000) < cfg.strangers_ppm;
        let known: Vec<usize> = self.neighbours(a).into_iter().filter(|&j| present(j)).collect();
        let pick = anybody(rng);
        if stranger || known.is_empty() {
            return Some(pick);
        }
        Some(known[pick % known.len()])
    }

    /// **Somebody for `a` to trade with today, and on what terms.** Without
    /// `credit_ppm` no terms are drawn and the trade is [`Social::partner`]'s,
    /// draw for draw. With it, the trade goes on credit with `credit_ppm` and
    /// is paid in cash otherwise; a trade on credit is drawn among the people
    /// `a` knows with `acquaintance_ppm` and among strangers otherwise, and a
    /// trade in cash the other way about. A side nobody stands on — `a`
    /// knows nobody, or everybody — gives way to the other.
    ///
    /// Three draws a trade whatever the graph says, so the stream does not
    /// depend on how many people anybody happens to know.
    pub fn trade(
        &self,
        cfg: &SocialConfig,
        rng: &mut Rng,
        a: usize,
        people: usize,
        present: &dyn Fn(usize) -> bool,
    ) -> Option<(usize, Option<Terms>)> {
        let Some(credit_ppm) = cfg.credit_ppm else {
            return self.partner(cfg, rng, a, people, present).map(|j| (j, None));
        };
        if people < 2 {
            return None;
        }
        let terms = if rng.below(PPM) < credit_ppm { Terms::Credit } else { Terms::Cash };
        let preferred = rng.below(PPM) < cfg.acquaintance_ppm;
        let pick = rng.next();
        let others: Vec<usize> = (0..people).filter(|&j| j != a && present(j)).collect();
        if others.is_empty() {
            return None;
        }
        let j = if !self.on {
            others[(pick % others.len() as u64) as usize]
        } else {
            let (known, strangers): (Vec<usize>, Vec<usize>) = others.into_iter().partition(|j| self.knows(a, *j));
            let among_known = preferred == (terms == Terms::Credit);
            let (first, other) = if among_known { (known, strangers) } else { (strangers, known) };
            let from = if first.is_empty() { other } else { first };
            from[(pick % from.len() as u64) as usize]
        };
        Some((j, Some(terms)))
    }
}
