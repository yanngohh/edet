//! The vectors a network gives back, kept per thread for the next query: [`Pooled`] holds a
//! spent network's allocations, trimmed to [`POOL_KEEP_ARCS`]. The thread-local pool hands
//! them to the next network built on the thread, and [`release_thread_scratch`] gives them
//! all back.

use super::network::{Aux, BALL, REGION};

/// A network's vectors, returned when it drops and handed to the next query
/// on the same thread.
///
/// **Reused, never read before it is written**: every vector is cleared and
/// refilled by the build or the search that takes it, so no answer can depend
/// on what the last query left. What the pool buys is the allocation: a query
/// over a hundred thousand accounts allocates tens of megabytes, and an
/// allocator that serves that from fresh pages faults on every one of them —
/// measured, a partial settlement at 10,000 accounts read 6.6 ms against 4.6
/// with the same code under a heap the allocator had grown differently, and
/// both read the same once the allocator's thresholds were pinned.
#[derive(Default)]
pub(super) struct Pooled {
    pub(super) to: Vec<usize>,
    pub(super) cap: Vec<u64>,
    pub(super) tail: Vec<u32>,
    pub(super) head_start: Vec<u32>,
    pub(super) head_arcs: Vec<u32>,
    pub(super) ledger_arc: Vec<((usize, usize), usize)>,
    pub(super) seed_arc: Vec<(usize, usize)>,
    pub(super) rev: Vec<(usize, u64)>,
    pub(super) aux: Aux,
}

/// **What a thread keeps between queries, in entries a vector**: no vector of
/// its two pooled networks has room for more than this many (half as many for
/// the edge-indexed ones), nor any array of its region and ball scratch, however
/// large a ledger it once searched. A network above it still builds at its own
/// size; only the memory is given back when it drops. Four million arcs is a
/// ledger of about 250,000 accounts at eight stakes each, the size the
/// connected ledger is held to, so the allocation the pool exists to save is
/// kept for every ledger below it; above it the pool would otherwise hold the
/// largest network ever built on every thread that ever built one, about 72
/// bytes an edge, twice. The bound counts entries, not bytes: two networks
/// with every vector at it are about a gigabyte, and a thread at the cap
/// ledger holds about 0.3 GiB. It is a thread's, and the process holds as many
/// as the threads that searched: the node's workers (one a core), the
/// blocking threads that ran a dry run or a cold page (each gone ten seconds
/// after its last), and the boot thread, which gives its replay's back
/// ([`release_thread_scratch`]).
pub const POOL_KEEP_ARCS: usize = 4 << 20;

thread_local! {
    pub(super) static POOL: std::cell::RefCell<Vec<Pooled>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// **Give back everything the calling thread keeps between queries**: its
/// pooled networks and its region and ball scratch, whole. For a thread that
/// will search no more, whose high-water mark [`POOL_KEEP_ARCS`] would
/// otherwise hold for the life of the process: the boot thread, once the
/// replay is done (`serve::build`). The next query on the thread allocates
/// afresh.
pub fn release_thread_scratch() {
    let _ = POOL.try_with(|pool| std::mem::take(&mut *pool.borrow_mut()));
    let _ = REGION.try_with(|scratch| std::mem::take(&mut *scratch.borrow_mut()));
    let _ = BALL.try_with(|scratch| std::mem::take(&mut *scratch.borrow_mut()));
}

/// The largest number of entries any vector the calling thread keeps between
/// queries has room for, its pooled networks and its region and ball scratch:
/// what [`POOL_KEEP_ARCS`] bounds, read by the cost harness.
pub fn pooled_arcs() -> usize {
    let pooled = POOL
        .try_with(|pool| pool.borrow().iter().map(Pooled::room).max().unwrap_or(0))
        .unwrap_or(0);
    let scratch = REGION.try_with(|scratch| scratch.borrow().room()).unwrap_or(0);
    let ball = BALL.try_with(|scratch| scratch.borrow().room()).unwrap_or(0);
    pooled.max(scratch).max(ball)
}

impl Pooled {
    /// Empty every vector and give back the room above `keep` arcs. Arc-indexed
    /// vectors keep `keep` entries, the edge-indexed ones half as many, and the
    /// node-indexed ones `keep`, there being no more nodes than arcs in any
    /// network that carries a path.
    fn trim(&mut self, keep: usize) {
        fn cut<T>(v: &mut Vec<T>, keep: usize) {
            v.clear();
            v.shrink_to(keep);
        }
        let edges = keep / 2;
        cut(&mut self.to, keep);
        cut(&mut self.cap, keep);
        cut(&mut self.tail, keep);
        cut(&mut self.head_start, keep);
        cut(&mut self.head_arcs, keep);
        cut(&mut self.ledger_arc, edges);
        cut(&mut self.seed_arc, keep);
        cut(&mut self.rev, edges);
        let aux = &mut self.aux;
        cut(&mut aux.mark, keep);
        cut(&mut aux.slot_of, keep);
        cut(&mut aux.cursor, keep);
        cut(&mut aux.level, keep);
        cut(&mut aux.next_arc, keep);
        aux.queue.clear();
        aux.queue.shrink_to(keep);
        cut(&mut aux.path, keep);
        cut(&mut aux.undo, keep);
        cut(&mut aux.rev_undo, keep);
    }

    /// The most arcs any vector here has room for, an edge counting as two.
    pub(super) fn room(&self) -> usize {
        let aux = &self.aux;
        [
            self.to.capacity(),
            self.cap.capacity(),
            self.tail.capacity(),
            self.head_start.capacity(),
            self.head_arcs.capacity(),
            self.ledger_arc.capacity().saturating_mul(2),
            self.seed_arc.capacity(),
            self.rev.capacity().saturating_mul(2),
            aux.mark.capacity(),
            aux.slot_of.capacity(),
            aux.cursor.capacity(),
            aux.level.capacity(),
            aux.next_arc.capacity(),
            aux.queue.capacity(),
            aux.path.capacity(),
            aux.undo.capacity(),
            aux.rev_undo.capacity(),
        ]
        .into_iter()
        .max()
        .unwrap_or(0)
    }

    /// Hand a spent network's vectors to the pool, trimmed to `keep`; a pool
    /// already holding two takes nothing.
    pub(super) fn retire(self, pool: &mut Vec<Pooled>, keep: usize) {
        if pool.len() < 2 {
            let mut spent = self;
            spent.trim(keep);
            pool.push(spent);
        }
    }
}
