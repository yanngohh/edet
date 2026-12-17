//! A bounded in-memory token-bucket rate limiter. Ingress admission
//! (empty-signer gating, membership checks) is a separate concern — this is
//! purely "how fast may this identity act", so a single misbehaving client
//! (or a flood of permissionless crank submissions) cannot swamp the mempool
//! or the pending-signature pool. Not a substitute for network-level DoS
//! protection; a stopgap sized for a dev/small-cluster deployment.

use std::collections::HashMap;
use std::time::Instant;

struct Bucket {
    tokens: f64,
    last: Instant,
}

/// Where a limiter reads the time a refill is measured against.
pub(crate) type Clock = fn() -> Instant;

/// **A clock that never moves**: the first instant it was read, for the life
/// of the process. A probe whose assertion a refill would decide sets it
/// (`RateLimiter::set_clock`, `NodeCore::freeze_limiters`), so the bucket
/// answers and not the machine's speed: on a loaded box a burst of a few
/// dozen requests takes most of a second, and a refill of eight tokens a
/// second hands back what the probe says is spent.
#[cfg(test)]
pub(crate) fn frozen() -> Instant {
    static AT: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *AT.get_or_init(Instant::now)
}

/// An hour past `frozen`: a probe that needs time to pass sets it in turn.
#[cfg(test)]
pub(crate) fn an_hour_later() -> Instant {
    frozen() + std::time::Duration::from_secs(3600)
}

pub struct RateLimiter {
    capacity: f64,
    refill_per_sec: f64,
    /// Bound on distinct tracked identities, so an attacker flooding with
    /// ever-new keys cannot grow this table without bound.
    ///
    /// When it fills, buckets that have refilled to capacity are swept before
    /// anything is refused — see `allow`. Refusing outright instead (the
    /// original rule) was fail-closed in the wrong direction: the table was
    /// never pruned, so 10 000 junk keys — needing no credential on the
    /// `/pending/sign` path, and measured at 244 ms of traffic — locked out
    /// every identity the node had not already seen, for the lifetime of the
    /// process rather than for a refill window.
    max_keys: usize,
    buckets: HashMap<Vec<u8>, Bucket>,
    /// How many times a key the table does not hold was turned away because
    /// every bucket it holds is mid-throttle (`admits`): the table full.
    refused_full: u64,
    /// `Instant::now`, and `frozen` in a probe that sets it.
    now: Clock,
}

/// **What a limiter's table holds**, for the metrics page
/// (`NodeCore::gauges`): its buckets (one refilled to capacity stays until
/// the table fills and sweeps it), its bound, and how many keys it turned
/// away full.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Table {
    pub held: usize,
    pub max: usize,
    pub refused_full: u64,
}

impl RateLimiter {
    pub fn new(capacity: f64, refill_per_sec: f64, max_keys: usize) -> RateLimiter {
        RateLimiter { capacity, refill_per_sec, max_keys, buckets: HashMap::new(), refused_full: 0, now: Instant::now }
    }

    /// What the table holds now (`Table`).
    pub fn table(&self) -> Table {
        Table { held: self.buckets.len(), max: self.max_keys, refused_full: self.refused_full }
    }

    /// Read the time from `now` from here on.
    #[cfg(test)]
    pub(crate) fn set_clock(&mut self, now: Clock) {
        self.now = now;
    }

    /// The tokens `key`'s bucket held when it was last asked or charged, or
    /// `None` for a key the table does not hold: what a probe reads to say
    /// whose budget a request spent.
    #[cfg(test)]
    pub(crate) fn tokens(&self, key: &[u8]) -> Option<f64> {
        self.buckets.get(key).map(|b| b.tokens)
    }

    /// Drop every bucket that has refilled to capacity.
    ///
    /// Evicting these is free, which is what makes a bounded table safe to
    /// prune at all. A never-seen key is created at full capacity, so a
    /// full bucket and an absent one grant exactly the same thing — dropping
    /// one resets nobody's limit, which was the whole objection to eviction.
    /// What cannot be evicted is a bucket still below capacity, because that
    /// is the only kind whose removal would hand someone back spent tokens.
    ///
    /// The attack this defeats therefore costs what it should: to keep the
    /// table full an attacker must hold `max_keys` buckets BELOW capacity,
    /// which means spending tokens on each one continuously rather than in a
    /// single burst — and the table self-heals the moment they stop. A bucket
    /// stays below capacity only while it is charged at least its refill, so
    /// where a wider bucket stands behind every key (`SourceLimiter`), that
    /// spending comes out of the wider one too: one holder of many keys under
    /// one prefix keeps at most the factor's worth of them below capacity for
    /// longer than a burst, however many keys it holds.
    fn sweep_full(&mut self, now: Instant) {
        let capacity = self.capacity;
        let refill = self.refill_per_sec;
        self.buckets.retain(|_, b| {
            let elapsed = now.duration_since(b.last).as_secs_f64();
            (b.tokens + elapsed * refill).min(capacity) < capacity
        });
    }

    /// True iff `key` may act now; consumes one token when it does.
    /// Take one token. See `allow_cost` — a request whose worst case is one
    /// unit of work.
    pub fn allow(&mut self, key: &[u8]) -> bool {
        self.allow_cost(key, 1.0)
    }

    /// Take `cost` tokens, so a budget can bound WORK rather than request
    /// count.
    ///
    /// The two are the same thing only where every request costs the same, and
    /// on the read surface they do not: a members listing answers a max-flow
    /// per member it serves, while a params read answers from a struct. A
    /// count-based budget sized for the cheap ones lets the expensive ones hold
    /// the node lock continuously, and one sized for the expensive ones refuses
    /// ordinary polling.
    ///
    /// A request is admitted when the bucket holds at least ONE token, and then
    /// charged `cost` — which may take the bucket negative. Refusing an
    /// expensive read outright until a full `cost` had accumulated would starve
    /// a caller whose budget is smaller than the price of one read; going
    /// negative instead makes them wait exactly as long as the work they did.
    pub fn allow_cost(&mut self, key: &[u8], cost: f64) -> bool {
        let now = (self.now)();
        if !self.admits(key, now) {
            return false;
        }
        self.charge(key, cost);
        true
    }

    /// Whether `key` holds the one token a request needs at `now`, and
    /// NOTHING spent: its bucket refilled to `now`, and made if it was absent
    /// and the table has room. A bucket made here is at capacity, which grants
    /// what an absent key grants, so asking costs nobody a token.
    fn admits(&mut self, key: &[u8], now: Instant) -> bool {
        if !self.buckets.contains_key(key) {
            if self.buckets.len() >= self.max_keys {
                self.sweep_full(now);
            }
            // Still full: every tracked identity is genuinely mid-throttle, so
            // this is real overload rather than a table stuffed with keys that
            // cost nothing to mint. Refusing here is the honest answer.
            if self.buckets.len() >= self.max_keys {
                self.refused_full += 1;
                return false;
            }
            self.buckets.insert(key.to_vec(), Bucket { tokens: self.capacity, last: now });
        }
        let bucket = self.buckets.get_mut(key).expect("just inserted or already present");
        let elapsed = now.duration_since(bucket.last).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * self.refill_per_sec).min(self.capacity);
        bucket.last = now;
        bucket.tokens >= 1.0
    }

    /// Hand back what `allow_cost` charged `key` for work that never ran, as
    /// far as the bucket's capacity: a bucket swept since is at capacity
    /// already.
    pub fn refund(&mut self, key: &[u8], cost: f64) {
        if let Some(bucket) = self.buckets.get_mut(key) {
            bucket.tokens = (bucket.tokens + cost.max(1.0)).min(self.capacity);
        }
    }

    /// Spend `cost`, and at least one token, from the bucket `admits` has just
    /// found holding one.
    fn charge(&mut self, key: &[u8], cost: f64) {
        if let Some(bucket) = self.buckets.get_mut(key) {
            bucket.tokens -= cost.max(1.0);
        }
    }
}

/// **A per-source budget charged at two widths**: a source's own key and,
/// where it has one, the wider prefix holding it (`core::Source`), each a
/// bucket of its own, the wide one `coarse_factor` times the narrow one's
/// capacity and refill, in a table of its own.
///
/// **A request spends in both or in neither.** Both buckets are asked before
/// either is charged, so a source refused by one bucket has spent nothing in
/// the other: a dry prefix costs a key under it none of its own budget, and a
/// dry key none of its prefix's, which its neighbours share.
pub struct SourceLimiter {
    fine: RateLimiter,
    coarse: RateLimiter,
}

impl SourceLimiter {
    pub fn new(capacity: f64, refill_per_sec: f64, max_keys: usize, coarse_factor: f64) -> SourceLimiter {
        SourceLimiter {
            fine: RateLimiter::new(capacity, refill_per_sec, max_keys),
            coarse: RateLimiter::new(capacity * coarse_factor, refill_per_sec * coarse_factor, max_keys),
        }
    }

    /// What the source's table and the prefixes' table hold, in that order.
    pub fn tables(&self) -> [Table; 2] {
        [self.fine.table(), self.coarse.table()]
    }

    /// Read the time from `now` from here on, in both tables.
    #[cfg(test)]
    pub(crate) fn set_clock(&mut self, now: Clock) {
        self.fine.set_clock(now);
        self.coarse.set_clock(now);
    }

    /// Whether `allow_cost` would admit this source now, with nothing spent:
    /// both buckets hold the one token a request needs.
    pub fn has_token(&mut self, fine: &[u8], coarse: Option<&[u8]>) -> bool {
        let now = (self.fine.now)();
        match coarse {
            None => self.fine.admits(fine, now),
            Some(coarse) => self.fine.admits(fine, now) && self.coarse.admits(coarse, now),
        }
    }

    /// Take `cost` tokens from `fine`'s bucket and from `coarse`'s, or from
    /// neither (`RateLimiter::allow_cost` for what a token buys). A source
    /// with no wider prefix spends its own bucket alone.
    pub fn allow_cost(&mut self, fine: &[u8], coarse: Option<&[u8]>, cost: f64) -> bool {
        let Some(coarse) = coarse else {
            return self.fine.allow_cost(fine, cost);
        };
        let now = (self.fine.now)();
        if !(self.fine.admits(fine, now) && self.coarse.admits(coarse, now)) {
            return false;
        }
        self.fine.charge(fine, cost);
        self.coarse.charge(coarse, cost);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A limiter whose clock stands still: nothing here is about how fast a
    /// bucket refills, and on a loaded box a second of deschedule between two
    /// calls hands back the very token an assertion says is spent.
    fn stopped(capacity: f64, refill_per_sec: f64, max_keys: usize) -> RateLimiter {
        let mut rl = RateLimiter::new(capacity, refill_per_sec, max_keys);
        rl.set_clock(frozen);
        rl
    }

    #[test]
    fn a_burst_within_capacity_passes_then_throttles() {
        let mut rl = stopped(3.0, 1.0, 10);
        assert!(rl.allow(b"a"));
        assert!(rl.allow(b"a"));
        assert!(rl.allow(b"a"));
        assert!(!rl.allow(b"a"), "a fourth immediate call must be throttled");
        assert!(rl.allow(b"b"), "a different key has its own, unspent bucket");
    }

    /// Capacity 1, so `a`'s single token is spent and its bucket is below
    /// capacity — the one kind that may not be evicted.
    #[test]
    fn the_key_table_fails_closed_while_every_tracked_identity_is_throttled() {
        let mut rl = stopped(1.0, 1.0, 1);
        assert!(rl.allow(b"a"));
        assert!(!rl.allow(b"b"), "a distinct identity is refused while the table is genuinely saturated");
    }

    /// **A key turned away by a full table is counted, and nothing else is.**
    /// What the metrics page says of the table (`Table`): a key throttled on
    /// its own bucket is not the table being full, and a sweep that frees a
    /// place refuses nobody.
    ///
    /// Mutation that bites: drop the count in `admits`.
    #[test]
    fn the_table_counts_the_keys_it_turns_away_full() {
        let mut rl = stopped(1.0, 1.0, 2);
        assert!(rl.allow(b"a") && rl.allow(b"b"));
        assert!(!rl.allow(b"a"), "a's own bucket is spent");
        assert_eq!(rl.table(), Table { held: 2, max: 2, refused_full: 0 }, "a throttled key is not a full table");
        assert!(!rl.allow(b"c") && !rl.allow(b"d"));
        assert_eq!(rl.table().refused_full, 2, "two keys turned away while every bucket is mid-throttle");
        rl.set_clock(an_hour_later);
        assert!(rl.allow(b"c"), "the sweep frees the table");
        assert_eq!(rl.table(), Table { held: 1, max: 2, refused_full: 2 }, "and refuses nobody");
    }

    /// The table has to be swept, or keys that cost an
    /// attacker nothing to mint wedged out every unseen identity for the
    /// life of the process. Buckets that have refilled to capacity grant
    /// exactly what an absent key grants, so sweeping them frees the table
    /// without returning a spent token to anybody.
    ///
    /// Mutation that bites: drop the `sweep_full` call in `allow_cost`; the
    /// genuine caller is refused an hour after the flood.
    #[test]
    fn a_flood_of_idle_keys_does_not_wedge_out_a_genuine_one() {
        let mut rl = stopped(2.0, 1.0, 16);
        for i in 0..16u32 {
            assert!(rl.allow(&i.to_le_bytes()), "the flood itself is served");
        }
        assert!(!rl.allow(b"genuine-co-signer"), "while every flooded bucket is spent, the table is full");
        // An hour on, every flooded bucket is back at capacity.
        rl.set_clock(an_hour_later);
        assert!(
            rl.allow(b"genuine-co-signer"),
            "PROVEN CLOSED: an identity the node has never seen is still admitted after the flood"
        );
    }

    /// The sweep must never hand back a token somebody already spent.
    #[test]
    fn sweeping_does_not_reset_a_bucket_that_is_still_throttled() {
        let mut rl = stopped(2.0, 1.0, 2);
        assert!(rl.allow(b"victim"));
        assert!(rl.allow(b"victim"));
        assert!(!rl.allow(b"victim"), "spent");
        // Fill the table so the next distinct key triggers a sweep.
        assert!(rl.allow(b"other"));
        let _ = rl.allow(b"newcomer");
        assert!(!rl.allow(b"victim"), "the victim's spent bucket survived the sweep");
    }

    fn tokens(rl: &RateLimiter, key: &[u8]) -> Option<f64> {
        rl.buckets.get(key).map(|b| b.tokens)
    }

    /// **A refusal spends nothing in either bucket.** A prefix that is dry
    /// refuses a key under it whose own bucket is full, and that bucket stays
    /// full; a key that is dry is refused before its prefix is asked.
    ///
    /// Mutation that bites: charge the fine bucket before asking the coarse
    /// one in `SourceLimiter::allow_cost`; the refused key is left at zero.
    #[test]
    fn a_refusal_by_either_bucket_charges_the_other_nothing() {
        let mut sl = SourceLimiter::new(2.0, 1.0, 16, 2.0);
        sl.set_clock(frozen);
        assert!(sl.allow_cost(b"a", Some(b"P"), 2.0), "a spends its whole bucket, half its prefix's");
        assert!(sl.allow_cost(b"b", Some(b"P"), 2.0), "b the other half");
        assert!(!sl.allow_cost(b"c", Some(b"P"), 2.0), "c's own bucket is full and its prefix's is dry");
        assert_eq!(tokens(&sl.fine, b"c"), Some(2.0), "and c's bucket is still full");
        assert!(!sl.allow_cost(b"a", Some(b"Q"), 1.0), "a is dry under any prefix");
        assert_eq!(tokens(&sl.coarse, b"Q"), None, "and the prefix it named was never charged");
        assert!(sl.allow_cost(b"d", None, 2.0), "a key with no prefix spends its own bucket alone");
        assert!(!sl.allow_cost(b"d", None, 1.0));
    }
}
