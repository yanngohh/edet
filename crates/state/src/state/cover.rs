//! **The cover index's keeper** (`flow::index`): exact or absent.
//!
//! The index reads the stakes, `reserved`, the pool's arcs, `committed` and the
//! seed members as new cover reads them (`State::seed_available`). Every write
//! to the first three is a journal write, and each of those journals keeps a
//! channel for the index alone (`Journal::take_index`), opened when the index
//! is built: before a search uses the index, the keeper drains the three
//! channels and relabels the keys they name (`CoverIndex::apply`), and the
//! seed arcs' room it reads afresh from `committed` and the seed vector the
//! search reads. **A write the index did not hear drops it**: a channel that
//! recorded `All` (an unattributable write, the epoch boundary's decay, a
//! re-denomination, a key set past the cap), one that is closed (a journal made
//! afresh: off the wire, from a map), and one drained by anybody but this
//! keeper (its token), each leave the index absent, and an absent index serves
//! nobody: today's search answers. So does a relabel past its budget.
//!
//! **An absent index is rebuilt where today's search would build the whole
//! network instead**: the reading's or the reservation's ball tier found no
//! ball. The rebuild is one pass per level, about a whole build each, and it
//! replaces that build. After a drop for the budget the keeper first lets
//! today's search pay `2^k - 1` whole builds, `k` the drops for the budget
//! since a guided search last answered (capped at [`STRIKES_CAP`]): a town that
//! keeps overflowing the budget (an exhausted one, where each release and
//! each purchase flips most of the ledger's reachability) pays one rebuild for
//! every `2^k` whole builds it already pays, a share that halves with each
//! strike.
//!
//! None of this is consensus: every search the index answers, today's answers
//! alike, arc for arc, and the index is never serialized. The audit holds it
//! to its certificate (`invariants`).

use std::collections::BTreeSet;

use edet_kernel::flow::{
    self,
    index::{CoverIndex, Guided, Maps, Moved},
};

use crate::journal::Dirty;
use crate::types::MemberId;

use super::State;

/// The budget drops since a guided search last answered past which the wait
/// before a rebuild stops doubling: at most 255 whole builds between two
/// rebuilds of a town that never stops overflowing.
pub const STRIKES_CAP: u32 = 8;

/// What the keeper has done, cumulative: what the node's metrics page reads.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct CoverCounts {
    /// Indices built from nothing.
    pub builds: u64,
    /// Indices dropped for a write they did not hear.
    pub unheard: u64,
    /// Indices dropped for a relabel past its budget.
    pub overflows: u64,
    /// Searches the index answered.
    pub guided: u64,
    /// Searches it declined, today's answering.
    pub declined: u64,
}

/// The index, and what the audit's certificate needs to know of it since it
/// last certified it.
#[derive(Clone, Default)]
pub struct CoverCache {
    index: Option<CoverIndex>,
    /// The token each journal's index channel held after this keeper last
    /// drained it: the stakes, `reserved`, the pool's arcs.
    tokens: [u64; 3],
    /// What moved since the last certificate: the accounts whose level moved
    /// and the seed arcs whose room did.
    moved: Moved,
    /// Whether the index was built from nothing since the last certificate,
    /// which the delta's induction cannot start from.
    rebuilt: bool,
    strikes: u32,
    wait: u64,
    counts: CoverCounts,
}

impl std::fmt::Debug for CoverCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoverCache")
            .field("present", &self.index.is_some())
            .field("counts", &self.counts)
            .finish_non_exhaustive()
    }
}

impl CoverCache {
    /// Whether an index is kept.
    pub fn present(&self) -> bool {
        self.index.is_some()
    }

    /// What the keeper has done ([`CoverCounts`]).
    pub fn counts(&self) -> CoverCounts {
        self.counts
    }

    /// The index, for a probe.
    pub fn index(&self) -> Option<&CoverIndex> {
        self.index.as_ref()
    }

    fn drop_index(&mut self, overflow: bool) {
        if self.index.take().is_none() {
            return;
        }
        if overflow {
            self.counts.overflows += 1;
            self.strikes = (self.strikes + 1).min(STRIKES_CAP);
            self.wait = (1u64 << self.strikes) - 1;
        } else {
            self.counts.unheard += 1;
        }
    }

    fn answered(&mut self) {
        self.counts.guided += 1;
        self.strikes = 0;
    }

    /// What moved since the audit last certified the index, and whether it
    /// was built from nothing since, read: what the delta's certificate will
    /// read, for a probe.
    pub fn since(&self) -> (&Moved, bool) {
        (&self.moved, self.rebuilt)
    }

    /// What moved since the audit last certified the index, and whether it
    /// was built from nothing since; cleared, for the next certificate.
    pub(crate) fn take_since(&mut self) -> (Moved, bool) {
        (std::mem::take(&mut self.moved), std::mem::take(&mut self.rebuilt))
    }

    /// For a mutation probe: drop the index as though a write went unheard.
    #[doc(hidden)]
    pub fn forget(&mut self) {
        self.drop_index(false);
    }

    #[cfg(test)]
    pub(crate) fn drop_index_for_test(&mut self, overflow: bool) {
        if self.index.is_none() {
            self.index = Some(CoverIndex::default());
        }
        self.drop_index(overflow);
    }

    #[cfg(test)]
    pub(crate) fn answered_for_test(&mut self) {
        self.answered();
    }

    /// For a mutation probe: the index, writable.
    #[cfg(test)]
    pub(crate) fn index_mut(&mut self) -> Option<&mut CoverIndex> {
        self.index.as_mut()
    }
}

/// A cover reading's network or the index, chosen once a purchase and read
/// up to thirty-eight times (`sale::covered_after_release`).
pub(crate) struct CoverReader {
    buyer: MemberId,
    seeds: Vec<(usize, u64)>,
    hint: u64,
    /// Whether the index answers this purchase's readings.
    guided: bool,
    /// Today's network, built where the index does not answer.
    built: Option<flow::Built>,
}

impl State {
    /// **The index in step with every write since it last was, or absent.**
    /// Drains the three channels whatever happens, so a channel never grows
    /// past what one sync relabels. `true` where the index is kept and exact
    /// for the maps as they stand and the seed vector `seeds`.
    pub(crate) fn cover_in_step(&mut self, seeds: &[(usize, u64)]) -> bool {
        let drains = [self.edges.take_index(), self.reserved.take_index(), self.pool_reserved.take_index()];
        if self.cover.index.is_none() {
            return false;
        }
        let mut arcs: BTreeSet<(usize, usize)> = BTreeSet::new();
        let mut heard = true;
        for (i, drain) in drains.into_iter().enumerate() {
            match drain {
                Some((dirty, token, next)) if token == self.cover.tokens[i] => {
                    self.cover.tokens[i] = next;
                    match dirty {
                        Dirty::Clean => {}
                        Dirty::Keys(keys) => arcs.extend(keys),
                        Dirty::All => heard = false,
                    }
                }
                _ => heard = false,
            }
        }
        if !heard {
            self.cover.drop_index(false);
            self.close_cover_channels();
            return false;
        }
        let n = self.flow_n();
        let applied = match Maps::new(self.edges.graph(), &self.reserved, &self.committed, &self.pool_reserved, seeds) {
            Some(maps) => Some(self.cover.index.as_mut().expect("checked above").apply(&maps, n, &arcs)),
            // No debtor-side index to read in-arcs by: nothing keeps the levels.
            None => None,
        };
        match applied {
            Some(Ok(moved)) => {
                self.cover.moved.absorb(moved);
                true
            }
            Some(Err(flow::index::Overflow)) => {
                self.cover.drop_index(true);
                self.close_cover_channels();
                false
            }
            None => {
                self.cover.drop_index(false);
                self.close_cover_channels();
                false
            }
        }
    }

    /// **The index as the next sync would leave it**, read without draining
    /// anything: a copy of the kept index relabelled for every write its
    /// channels hold, or `None` where the sync would find it absent or drop
    /// it. What the cold audit certifies, so the definition and
    /// `audit_with_cache` read one index.
    pub(crate) fn cover_settled(&self, seeds: &[(usize, u64)]) -> Option<CoverIndex> {
        let index = self.cover.index.as_ref()?;
        let pending = [self.edges.index_pending(), self.reserved.index_pending(), self.pool_reserved.index_pending()];
        let mut arcs: BTreeSet<(usize, usize)> = BTreeSet::new();
        for (i, channel) in pending.into_iter().enumerate() {
            let (dirty, token) = channel?;
            if token != self.cover.tokens[i] {
                return None;
            }
            match dirty {
                Dirty::Clean => {}
                Dirty::Keys(keys) => arcs.extend(keys.iter().copied()),
                Dirty::All => return None,
            }
        }
        let maps = Maps::new(self.edges.graph(), &self.reserved, &self.committed, &self.pool_reserved, seeds)?;
        let mut settled = index.clone();
        settled.apply(&maps, self.flow_n(), &arcs).ok()?;
        Some(settled)
    }

    /// An absent index's channels record nothing: no write pays for them, and
    /// the next build opens them again. A closed channel is what a fresh
    /// journal has, so a reader never takes one for a record.
    fn close_cover_channels(&mut self) {
        self.edges.close_index();
        self.reserved.close_index();
        self.pool_reserved.close_index();
    }

    /// Build the index from nothing, from the maps as they stand, and open
    /// the channels that keep it. `false` where the graph keeps no debtor-side
    /// index.
    pub(crate) fn cover_rebuild(&mut self, seeds: &[(usize, u64)]) -> bool {
        let n = self.flow_n();
        let Some(index) = Maps::new(self.edges.graph(), &self.reserved, &self.committed, &self.pool_reserved, seeds)
            .map(|maps| CoverIndex::build(&maps, n))
        else {
            return false;
        };
        self.cover.tokens = [self.edges.open_index(), self.reserved.open_index(), self.pool_reserved.open_index()];
        self.cover.index = Some(index);
        self.cover.rebuilt = true;
        self.cover.moved = Moved::default();
        self.cover.counts.builds += 1;
        true
    }

    /// **Build the cover index from nothing, now**, over the seed vector new
    /// cover reads: what the keeper does where today's search would build the
    /// whole network, for a probe and for a node that would rather pay it
    /// before a block than inside one. `false` where the stakes keep no
    /// debtor-side index.
    pub fn rebuild_cover(&mut self) -> bool {
        let seeds = self.seed_available();
        self.cover_rebuild(&seeds)
    }

    /// Bring the cover index in step with every write since it last was, or
    /// drop it ([`State::cover_in_step`] over the seed vector new cover reads);
    /// `true` where it is kept.
    pub fn cover_index_in_step(&mut self) -> bool {
        let seeds = self.seed_available();
        self.cover_in_step(&seeds)
    }

    /// **Where today's search is about to build the whole network**: rebuild
    /// the absent index instead, unless the wait after a drop for the budget
    /// still runs. `true` where the index is now kept.
    pub(crate) fn cover_rebuild_instead(&mut self, seeds: &[(usize, u64)]) -> bool {
        if self.cover.index.is_some() {
            return false;
        }
        if self.cover.wait > 0 {
            self.cover.wait -= 1;
            return false;
        }
        self.cover_rebuild(seeds)
    }

    /// **A pooled reservation through the index**: `flow::reserve_pooled` (or
    /// `_up_to` where `partial`) as today answers it, the index first where it
    /// is in step, else today's ball, and where no ball carries it the index
    /// rebuilt (by the policy above) or today's whole search.
    pub(crate) fn reserve_pooled_covered(
        &mut self,
        debtor: usize,
        want: u64,
        seeds: &[(usize, u64)],
        partial: bool,
    ) -> Option<flow::Shift> {
        let at_least = if partial { 1 } else { want };
        if self.cover_in_step(seeds) {
            return self.reserve_pooled_guided(debtor, want, at_least, seeds, flow::Tiers::Both);
        }
        let n = self.flow_n();
        match flow::reserve_pooled_tiered(
            self.edges.graph(),
            self.reserved.raw_mut(),
            &mut self.committed,
            flow::PoolMut { arcs: self.pool_reserved.raw_mut(), seed: &mut self.pool_committed },
            seeds,
            debtor,
            n,
            want,
            at_least,
            false,
            flow::Tiers::Ball,
        ) {
            Ok(shift) => shift,
            Err(flow::NoBall) if self.cover_rebuild_instead(seeds) => {
                self.reserve_pooled_guided(debtor, want, at_least, seeds, flow::Tiers::Whole)
            }
            Err(flow::NoBall) => self.reserve_pooled_today(debtor, want, at_least, seeds, flow::Tiers::Whole),
        }
    }

    /// The guided reservation on the kept index, today's (`fallback` tiers)
    /// where it declines.
    fn reserve_pooled_guided(
        &mut self,
        debtor: usize,
        want: u64,
        at_least: u64,
        seeds: &[(usize, u64)],
        fallback: flow::Tiers,
    ) -> Option<flow::Shift> {
        let n = self.flow_n();
        let index = self.cover.index.as_ref().expect("an index in step");
        match flow::index::reserve_pooled_guided(
            index,
            self.edges.graph(),
            self.reserved.raw_mut(),
            &mut self.committed,
            flow::PoolMut { arcs: self.pool_reserved.raw_mut(), seed: &mut self.pool_committed },
            seeds,
            debtor,
            n,
            want,
            at_least,
        ) {
            Guided::Answered(shift) => {
                self.cover.answered();
                shift
            }
            Guided::Declined => {
                self.cover.counts.declined += 1;
                self.reserve_pooled_today(debtor, want, at_least, seeds, fallback)
            }
        }
    }

    fn reserve_pooled_today(
        &mut self,
        debtor: usize,
        want: u64,
        at_least: u64,
        seeds: &[(usize, u64)],
        tiers: flow::Tiers,
    ) -> Option<flow::Shift> {
        let n = self.flow_n();
        flow::reserve_pooled_tiered(
            self.edges.graph(),
            self.reserved.raw_mut(),
            &mut self.committed,
            flow::PoolMut { arcs: self.pool_reserved.raw_mut(), seed: &mut self.pool_committed },
            seeds,
            debtor,
            n,
            want,
            at_least,
            false,
            tiers,
        )
        .expect("the whole tier answers")
    }

    /// **The reader of `buyer`'s cover**, chosen once a purchase: the index
    /// where it is in step (or rebuilt where today's would build the whole
    /// network), else today's `flow::Built`. A seed member's own reading leaves
    /// its own seed arc out and reads forward only, which no index level
    /// does: it is today's. `None` for a buyer that cannot draw.
    pub(crate) fn cover_reader(&mut self, buyer: MemberId, hint: u64) -> Option<CoverReader> {
        let m = self.members.get(&buyer)?;
        if !matches!(m.status, crate::types::MemberStatus::Active) {
            return None;
        }
        #[cfg(test)]
        crate::sale::SEARCHES.with(|c| c.borrow_mut().builds += 1);
        let (seeds, n, target) = (self.seed_available(), self.flow_n(), buyer as usize);
        let mut reader = CoverReader { buyer, seeds, hint, guided: false, built: None };
        if self.is_seed_member(buyer) {
            reader.built = Some(flow::Built::capacity(
                self.edges.graph(),
                &self.reserved,
                &self.committed,
                &reader.seeds,
                &[target],
                n,
                hint,
            ));
            return Some(reader);
        }
        if self.cover_in_step(&reader.seeds) {
            reader.guided = true;
            return Some(reader);
        }
        reader.built = flow::Built::capacity_in_by_ball(
            self.edges.graph(),
            (&self.reserved, &self.committed),
            &self.pool_reserved,
            &reader.seeds,
            &[target],
            n,
            false,
            hint,
        );
        if reader.built.is_none() {
            if self.cover_rebuild_instead(&reader.seeds) {
                reader.guided = true;
            } else {
                reader.built = Some(self.cover_built(&reader));
            }
        }
        Some(reader)
    }

    /// Today's network for a reader, whole tier included.
    fn cover_built(&self, reader: &CoverReader) -> flow::Built {
        flow::Built::capacity_in(
            self.edges.graph(),
            (&self.reserved, &self.committed),
            &self.pool_reserved,
            &reader.seeds,
            &[reader.buyer as usize],
            self.flow_n(),
            false,
            reader.hint,
        )
    }

    /// **What the buyer `reader` reads for could draw once `seller` has paid
    /// `release` of its pooled draw down**, stopping at `limit`: the release
    /// taken out of the live maps and put back exactly, by the index or by
    /// today's network (`flow::Built::residual_with_release`), so nothing is
    /// copied, nothing is written and nothing is built that the index answers.
    pub(crate) fn residual_after_pool_release(
        &mut self,
        reader: &mut CoverReader,
        seller: MemberId,
        release: u64,
        limit: u64,
    ) -> u64 {
        if limit == 0 {
            return 0;
        }
        if reader.guided {
            let n = self.flow_n();
            let answer = match self.cover.index.as_ref() {
                Some(index) => flow::index::cover_figure_guided(
                    index,
                    self.edges.graph(),
                    self.reserved.raw_mut(),
                    &mut self.committed,
                    flow::PoolMut { arcs: self.pool_reserved.raw_mut(), seed: &mut self.pool_committed },
                    &reader.seeds,
                    reader.buyer as usize,
                    n,
                    seller as usize,
                    release,
                    limit,
                ),
                None => Guided::Declined,
            };
            match answer {
                Guided::Answered(figure) => {
                    self.cover.answered();
                    return figure;
                }
                Guided::Declined => {
                    self.cover.counts.declined += 1;
                    reader.guided = false;
                }
            }
        }
        if reader.built.is_none() {
            reader.built = Some(self.cover_built(reader));
        }
        let built = reader.built.as_mut().expect("built above");
        built.residual_with_release(
            self.edges.graph(),
            self.reserved.raw_mut(),
            &mut self.committed,
            flow::PoolMut { arcs: self.pool_reserved.raw_mut(), seed: &mut self.pool_committed },
            seller as usize,
            release,
            limit,
        )
    }
}
