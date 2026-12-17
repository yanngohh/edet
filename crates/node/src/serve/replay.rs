//! **A viewer credential is single-use inside its window, and no flood makes
//! one reusable.**
//!
//! Every authenticated read carries its own signature over the path, the
//! body, a timestamp and a nonce (`auth::viewer_auth_message`), so whoever
//! reads one off the wire could present it again, as that member, until its
//! window closes. Refusing the second presentation makes a captured credential
//! worthless; this is the store that remembers the first.
//!
//! **Ed25519 is deterministic**, so the message carries a nonce before a
//! signature-keyed store can exist at all: two honest reads of the same path in
//! the same second would otherwise carry the *same* signature, and the second
//! would be refused. The nonce is 16 random bytes, part of the signed bytes and
//! carried in its own header.
//!
//! **No entry leaves before its window closes.** A store with one ceiling over
//! everybody has two answers when the ceiling is reached, and both are levers
//! for whoever fills it: evicting the oldest makes an honest read replayable
//! inside its window, and refusing the newest is censorship by filling. So
//! there is no shared ceiling. Every verified signature is counted in its
//! HOLDER's share, and a share that is full refuses its holder's next read and
//! nobody else's:
//!
//! - **A member** (a key the ledger attributes) holds `MAX_PER_MEMBER`. A
//!   member is a seated row, a stock priced by a reservation in the cut, so the
//!   number of shares is bounded by the seats and buying one more costs a seat.
//!   The share is sized above what one SOURCE's read budget can admit in the
//!   longest life of an entry — a source being an IPv4 address or the IPv6
//!   prefix holding an address (`core::source_key`, a /64 at the finest), since
//!   a budget keyed on a whole IPv6 address is one an ordinary host multiplies
//!   by 2^64. An entry lives until `ts + skew`, and `ts` may be up to `skew`
//!   ahead, so `2 × TIMESTAMP_SKEW_SECS` (120 s); the per-source budget admits
//!   `READ_BUCKET_CAPACITY + READ_BUCKET_REFILL_PER_SEC × 120` (120 + 30 × 120
//!   = 3,720) one-token reads in that time
//!   (`a_members_share_outlasts_what_one_source_may_read_in_a_window`). A read
//!   that carries a credential which verifies spends the member's own bucket,
//!   the size of one source's, wherever it is read from
//!   (`NodeCore::allow_member_read_cost`), so a member meets its read budget
//!   before its share. Only a read the member's bucket is not charged for meets
//!   the share: a corridor view's reader signing from many sources at once, the
//!   /64s of one /48 among them, whose shared bucket admits the coarse factor's
//!   sources' worth (`Config::ipv6_coarse_factor`, 119,040 at the default 32),
//!   and then only its own reads are refused.
//! - **A key no member holds** is free to mint, so every such key is ONE party:
//!   they share `MAX_UNATTRIBUTED`. A flood of fresh keys fills that class and
//!   refuses only keys with no account (a device polling for its first seat),
//!   for as long as the flood is kept up and at most `2 × skew` after; it never
//!   reaches a member's share. Each source pays its read budget to add to it
//!   (3,720 entries in an entry's life), so filling the 16,384 takes at least
//!   five sources for the whole window: five IPv4 addresses or five IPv6
//!   prefixes, never five addresses of one host's /64. **One /48 holds five
//!   /64s**, and its own bucket, charged beside theirs, admits the coarse
//!   factor's /64s' worth in the window (`Config::ipv6_coarse_factor`, 119,040
//!   at the default 32), so at a factor of five or more the holder of one /48
//!   fills the class alone, and at four or less it takes two; what the /48's
//!   bucket bounds is how far past that it reads, never this class.
//!
//! - **A partner's validator** (a consensus key of the set a corridor records,
//!   reading that corridor's views, `auth::CorridorReader`) holds
//!   `MAX_PER_MEMBER` of its own. Those keys are a stock the ledger bounds,
//!   `corridor::MAX_PARTNER_SET` a corridor, written by a vote, so they share
//!   nothing with the class anyone can mint keys into: a flood of fresh keys
//!   never stops a partner reading the sends it mirrors.
//!
//! The store is therefore bounded by `(seats + recorded partner keys) ×
//! MAX_PER_MEMBER + MAX_UNATTRIBUTED` entries, a node at rest holds nothing,
//! and the probe that holds the rule is
//! `a_flood_cannot_make_a_fresh_honest_read_replayable`.
//!
//! **A validator's post to `/p2p/*` is spent in a store of the same shape**
//! (`SeenNonces`, `super::p2p`), keyed on the signing consensus key and the
//! nonce it signed, so a signature is never the key and no malleated copy of
//! one is fresh. Each key of the set the ledger names holds `MAX_PER_VALIDATOR`:
//! the set is a stock the ledger bounds, written by the seed's vote, and a key
//! outside it never reaches the store. The share is sized above what that
//! key's own gossip bucket admits in the longest life of an entry
//! (`a_validators_share_outlasts_what_its_gossip_bucket_admits_in_a_window`),
//! so the bucket refuses a validator before its share does, and the store is
//! bounded by `set × MAX_PER_VALIDATOR`.
//!
//! Only VERIFIED signatures enter: a share is filled by signatures its holder
//! made, never by bytes anybody can send.

use std::collections::{BTreeMap, HashMap, HashSet};

use edet_state::types::{Key, MemberId};

/// The verified signatures one member may hold inside the window. See the
/// module comment for why it is per member and how it relates to the read
/// budget.
pub(crate) const MAX_PER_MEMBER: usize = 4_096;

/// The verified signatures every key no member holds may hold together.
///
/// An onboarding device signs two reads a poll (`whois` and its queue by key),
/// which at the wallet's 1.5-second poll is 160 inside the longest window, so
/// this carries about a hundred devices awaiting their first seat at once.
pub(crate) const MAX_UNATTRIBUTED: usize = 16_384;

/// The verified `/p2p/*` posts one validator's consensus key may hold inside
/// the window (`SeenNonces`): above the 31,744 posts its own gossip bucket
/// admits in the longest life of an entry, `GOSSIP_BUCKET_CAPACITY +
/// GOSSIP_REFILL_PER_SEC × 2 × TIMESTAMP_SKEW_SECS` (1,024 + 256 × 120) at the
/// least a post costs, one token (`http::read_cost`).
pub(crate) const MAX_PER_VALIDATOR: usize = 32_768;

/// Whose share a verified signature is counted in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Holder {
    /// A key the ledger attributes to this member.
    Member(MemberId),
    /// A key no member holds, any of them: a class anyone can add a key to is
    /// one party.
    Unattributed,
    /// A consensus key of a partner set this ledger records, reading the
    /// corridor that records it: a share of its own, as a member's.
    Partner(Key),
    /// A consensus key of the set this ledger names, posting to `/p2p/*`
    /// (`super::p2p`): a share of its own, `MAX_PER_VALIDATOR`.
    Validator(Key),
}

/// What became of a presented signature.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Admission {
    /// First seen inside its window: admitted and remembered.
    Fresh,
    /// Already presented inside its window.
    Replayed,
    /// The holder's share is full: refused, and NOT remembered, so the same
    /// credential may be presented again once the share has room.
    Full,
}

/// The verified credentials still inside their window, each named by `E`.
///
/// `seen` answers "has this exact credential been presented", `by_expiry`
/// "which of them may be forgotten now", and `held` "how full is this holder's
/// share". The set is one set over every holder, so a credential is spent
/// whichever share counted it.
pub(crate) struct Seen<E> {
    by_expiry: BTreeMap<u64, Vec<(E, Holder)>>,
    seen: HashSet<E>,
    held: HashMap<Holder, usize>,
    /// Shares in place of the defaults, for a probe that has to fill them:
    /// `(per_member, unattributed)`, a validator's share taking the first.
    /// `None` means `MAX_PER_MEMBER`, `MAX_UNATTRIBUTED` and
    /// `MAX_PER_VALIDATOR`.
    caps: Option<(usize, usize)>,
}

/// The verified viewer signatures still inside their window (`super::auth`).
pub(crate) type SeenSignatures = Seen<[u8; 64]>;

/// **The verified `/p2p/*` posts still inside their window**
/// (`super::p2p`), each named by the consensus key that signed it and the
/// nonce it signed: the same key and nonce are one post whatever signature
/// bytes carry them.
pub(crate) type SeenNonces = Seen<([u8; 32], [u8; 16])>;

impl<E> Default for Seen<E> {
    fn default() -> Self {
        Seen { by_expiry: BTreeMap::new(), seen: HashSet::new(), held: HashMap::new(), caps: None }
    }
}

impl<E: Copy + Eq + std::hash::Hash> Seen<E> {
    /// A store with smaller shares, for the probes that have to fill them.
    #[cfg(test)]
    pub(crate) fn with_caps(per_member: usize, unattributed: usize) -> Self {
        Seen { caps: Some((per_member, unattributed)), ..Default::default() }
    }

    fn share(&self, holder: Holder) -> usize {
        match (holder, self.caps) {
            (Holder::Member(_) | Holder::Partner(_) | Holder::Validator(_), Some((member, _))) => member,
            (Holder::Unattributed, Some((_, unattributed))) => unattributed,
            (Holder::Member(_) | Holder::Partner(_), None) => MAX_PER_MEMBER,
            (Holder::Unattributed, None) => MAX_UNATTRIBUTED,
            (Holder::Validator(_), None) => MAX_PER_VALIDATOR,
        }
    }

    /// Record `sig` in `holder`'s share, or say why not.
    ///
    /// `ts` is the timestamp the signature covers, which decides when the
    /// entry may be forgotten: the credential is refused by the skew check
    /// past `ts + skew` whatever this store holds, so keeping it longer buys
    /// nothing. A replay is reported before a full share, so a captured
    /// credential reads as spent however full its holder's share is.
    pub(crate) fn admit(&mut self, sig: E, holder: Holder, ts: u64, now: u64, skew: u64) -> Admission {
        self.prune(now);
        if self.seen.contains(&sig) {
            return Admission::Replayed;
        }
        let held = self.held.get(&holder).copied().unwrap_or(0);
        if held >= self.share(holder) {
            return Admission::Full;
        }
        self.seen.insert(sig);
        self.held.insert(holder, held + 1);
        self.by_expiry.entry(ts.saturating_add(skew)).or_default().push((sig, holder));
        Admission::Fresh
    }

    /// Whether `sig` is already held, spent by whoever: a read that asks
    /// without spending (`auth::corridor_partner`).
    pub(crate) fn holds(&self, sig: &E) -> bool {
        self.seen.contains(sig)
    }

    /// Forget every signature whose window has closed. Called by `admit` and
    /// again after each committed block, so a node that stops being read stops
    /// holding anything.
    pub(crate) fn prune(&mut self, now: u64) {
        let live = self.by_expiry.split_off(&now);
        for (_, bucket) in std::mem::replace(&mut self.by_expiry, live) {
            for (sig, holder) in bucket {
                self.seen.remove(&sig);
                if let Some(n) = self.held.get_mut(&holder) {
                    *n -= 1;
                    if *n == 0 {
                        self.held.remove(&holder);
                    }
                }
            }
        }
    }

    /// How many verified signatures are held inside their windows, every
    /// holder's together: the metrics page's `edet_viewer_seen`.
    pub(crate) fn len(&self) -> usize {
        self.seen.len()
    }

    #[cfg(test)]
    pub(crate) fn held_by(&self, holder: Holder) -> usize {
        self.held.get(&holder).copied().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::auth::TIMESTAMP_SKEW_SECS;
    use crate::serve::http::read_cost;

    const SKEW: u64 = 60;

    /// Distinct signatures, as many as a probe needs.
    fn sig(n: u32) -> [u8; 64] {
        let mut s = [0u8; 64];
        s[..4].copy_from_slice(&n.to_le_bytes());
        s
    }

    /// Mutation that bites: drop the `seen.contains` check in `admit`; the
    /// second presentation is admitted.
    #[test]
    fn a_signature_is_admitted_once_inside_its_window() {
        let mut seen = SeenSignatures::default();
        assert_eq!(seen.admit(sig(1), Holder::Member(0), 1000, 1000, SKEW), Admission::Fresh);
        assert_eq!(seen.admit(sig(1), Holder::Member(0), 1000, 1000, SKEW), Admission::Replayed);
        assert_eq!(seen.admit(sig(1), Holder::Member(7), 1000, 1000, SKEW), Admission::Replayed, "whoever presents it");
        assert_eq!(seen.admit(sig(2), Holder::Member(0), 1000, 1000, SKEW), Admission::Fresh, "a different one is not");
    }

    /// A store that never forgot would grow without bound on a node nobody
    /// attacks. Past the window the credential is refused by the skew check
    /// anyway, so holding it buys nothing.
    ///
    /// Mutation that bites: skip the share bookkeeping in `prune`; the share
    /// below stays full after its window closed.
    #[test]
    fn a_closed_window_is_forgotten_and_frees_its_share() {
        let mut seen = SeenSignatures::with_caps(1, 1);
        assert_eq!(seen.admit(sig(1), Holder::Member(0), 1000, 1000, SKEW), Admission::Fresh);
        assert_eq!(seen.admit(sig(2), Holder::Member(0), 1000, 1000, SKEW), Admission::Full);
        seen.prune(1000 + SKEW + 1);
        assert_eq!(seen.len(), 0, "the window closed");
        assert_eq!(seen.held_by(Holder::Member(0)), 0);
        assert_eq!(seen.admit(sig(2), Holder::Member(0), 1061, 1061, SKEW), Admission::Fresh, "and the share has room");
    }

    /// **The rule the store exists for, over a set and over time.** One honest
    /// member reads; then every other member fills its share past the brim and
    /// a flood of keys no member holds fills theirs, round after round across
    /// the whole window. The honest read stays spent until its window closes,
    /// and the honest member, reading every other second, is never refused.
    ///
    /// Mutation that bites: one ceiling over the whole store that evicts its
    /// oldest bucket when reached (the shape this replaced). The honest
    /// signature, signed a skew ahead, becomes the oldest bucket halfway
    /// through the window, is forgotten and is admitted again.
    #[test]
    fn a_flood_cannot_make_a_fresh_honest_read_replayable() {
        let (per_member, unattributed) = (64, 256);
        let mut seen = SeenSignatures::with_caps(per_member, unattributed);
        let honest = Holder::Member(0);
        let start = 10_000;
        // Signed a full skew AHEAD, so the entry lives the longest a
        // timestamp lets it: until `start + 2 × SKEW`.
        assert_eq!(seen.admit(sig(0), honest, start + SKEW, start, SKEW), Admission::Fresh);

        let mut next = 1u32;
        let mut refused = 0;
        for now in start..start + 2 * SKEW {
            for member in 1..=50u64 {
                for _ in 0..3 {
                    match seen.admit(sig(next), Holder::Member(member), now, now, SKEW) {
                        Admission::Fresh => {}
                        Admission::Full => refused += 1,
                        Admission::Replayed => panic!("a fresh signature is never a replay"),
                    }
                    next += 1;
                }
            }
            for _ in 0..200 {
                if seen.admit(sig(next), Holder::Unattributed, now, now, SKEW) == Admission::Full {
                    refused += 1;
                }
                next += 1;
            }
            assert_eq!(
                seen.admit(sig(0), honest, start + SKEW, now, SKEW),
                Admission::Replayed,
                "at {now} the honest read is still spent"
            );
            if (now - start) % 2 == 0 {
                assert_eq!(
                    seen.admit(sig(next), honest, now, now, SKEW),
                    Admission::Fresh,
                    "and at {now} the honest member's next read is admitted"
                );
                next += 1;
            }
            for member in 1..=50u64 {
                assert!(seen.held_by(Holder::Member(member)) <= per_member);
            }
            assert!(seen.held_by(Holder::Unattributed) <= unattributed);
        }
        assert!(refused > 0, "the flood did reach the shares");
        assert!(seen.held_by(honest) <= per_member);

        // Once its window has closed the honest credential is refused by the
        // skew check, not by this store, which has forgotten it.
        seen.prune(start + 2 * SKEW + 1);
        assert_eq!(seen.admit(sig(0), honest, start + 2 * SKEW + 1, start + 2 * SKEW + 1, SKEW), Admission::Fresh);
    }

    /// A full share refuses its holder only, and keeps nothing of the refusal,
    /// so the same credential is admitted once there is room.
    ///
    /// Mutation that bites: insert into `seen` before the share check; the
    /// refused credential then reads as a replay forever.
    #[test]
    fn a_full_share_refuses_its_holder_and_nobody_else() {
        let mut seen = SeenSignatures::with_caps(2, 2);
        assert_eq!(seen.admit(sig(1), Holder::Member(3), 1000, 1000, SKEW), Admission::Fresh);
        assert_eq!(seen.admit(sig(2), Holder::Member(3), 1000, 1000, SKEW), Admission::Fresh);
        assert_eq!(seen.admit(sig(3), Holder::Member(3), 1000, 1000, SKEW), Admission::Full);
        assert_eq!(seen.admit(sig(4), Holder::Member(4), 1000, 1000, SKEW), Admission::Fresh, "another member");
        assert_eq!(
            seen.admit(sig(5), Holder::Unattributed, 1000, 1000, SKEW),
            Admission::Fresh,
            "a key with no account"
        );
        seen.prune(1000 + SKEW + 1);
        assert_eq!(seen.admit(sig(3), Holder::Member(3), 1061, 1061, SKEW), Admission::Fresh);
    }

    /// The figure the member share rests on: one source — an IPv4 address or
    /// an IPv6 prefix (`core::source_key`) — cannot fill it inside the longest
    /// life of an entry.
    ///
    /// Mutation that bites: lower `MAX_PER_MEMBER` below 3,720, or raise the
    /// read bucket past it.
    #[test]
    fn a_members_share_outlasts_what_one_source_may_read_in_a_window() {
        let window = 2 * TIMESTAMP_SKEW_SECS;
        let one_source =
            crate::serve::core::READ_BUCKET_CAPACITY + crate::serve::core::READ_BUCKET_REFILL_PER_SEC * window as f64;
        assert!(MAX_PER_MEMBER as f64 >= one_source, "{MAX_PER_MEMBER} < {one_source}");
    }

    /// **A validator's post is spent by its key and its nonce**, in that key's
    /// own share: the same nonce from the same key is a replay whatever
    /// signature bytes carry it, the same nonce from another key is another
    /// post, and a full share refuses its own key only.
    ///
    /// Mutation that bites: count every validator in one share (`admit`
    /// keying `held` on `Holder::Validator` whatever its key); b's post reads
    /// as full.
    #[test]
    fn a_validators_posts_are_spent_by_key_and_nonce_in_its_own_share() {
        let mut seen = SeenNonces::with_caps(2, 2);
        let (a, b) = ([0xA1u8; 32], [0xB2u8; 32]);
        let nonce = |n: u8| [n; 16];
        assert_eq!(seen.admit((a, nonce(1)), Holder::Validator(a), 1000, 1000, SKEW), Admission::Fresh);
        assert_eq!(seen.admit((a, nonce(1)), Holder::Validator(a), 1000, 1000, SKEW), Admission::Replayed);
        assert_eq!(seen.admit((b, nonce(1)), Holder::Validator(b), 1000, 1000, SKEW), Admission::Fresh, "another key");
        assert_eq!(seen.admit((a, nonce(2)), Holder::Validator(a), 1000, 1000, SKEW), Admission::Fresh);
        assert_eq!(seen.admit((a, nonce(3)), Holder::Validator(a), 1000, 1000, SKEW), Admission::Full, "a's share");
        assert_eq!(seen.admit((b, nonce(3)), Holder::Validator(b), 1000, 1000, SKEW), Admission::Fresh, "b's is not");
        assert_eq!(SeenNonces::default().share(Holder::Validator(a)), MAX_PER_VALIDATOR);
    }

    /// The figure the validator share rests on: one validator's own gossip
    /// bucket (`NodeCore::allow_validator_gossip_cost`) cannot fill it inside
    /// the longest life of an entry, at the least a post costs.
    ///
    /// Mutation that bites: lower `MAX_PER_VALIDATOR` below 31,744, or raise
    /// the gossip bucket past it.
    #[test]
    fn a_validators_share_outlasts_what_its_gossip_bucket_admits_in_a_window() {
        use crate::serve::core::{GOSSIP_BUCKET_CAPACITY, GOSSIP_REFILL_PER_SEC};
        let window = 2 * TIMESTAMP_SKEW_SECS;
        let one_key = GOSSIP_BUCKET_CAPACITY + GOSSIP_REFILL_PER_SEC * window as f64;
        assert!(MAX_PER_VALIDATOR as f64 >= one_key, "{MAX_PER_VALIDATOR} < {one_key}");
        assert!(read_cost("/p2p/tx", 0) >= 1.0, "a post costs a token at the least");
    }

    /// The figures the unattributed class's comment rests on: four sources
    /// cannot fill it inside the longest life of an entry and five can, and
    /// the bucket of one /48 at the default coarse factor, charged beside its
    /// /64s', admits more than it holds, so one /48 fills it alone there.
    ///
    /// Mutation that bites: lower `core::COARSE_SOURCE_FACTOR` below five, or
    /// move `MAX_UNATTRIBUTED` past five sources' reads; the comment is then
    /// wrong and this says so.
    #[test]
    fn the_unattributed_class_takes_five_sources_and_one_48_holds_them() {
        use crate::serve::core::{COARSE_SOURCE_FACTOR, READ_BUCKET_CAPACITY, READ_BUCKET_REFILL_PER_SEC};
        let window = 2 * TIMESTAMP_SKEW_SECS;
        let one_source = READ_BUCKET_CAPACITY + READ_BUCKET_REFILL_PER_SEC * window as f64;
        let class = MAX_UNATTRIBUTED as f64;
        assert!(4.0 * one_source < class && class <= 5.0 * one_source, "{class} against {one_source} a source");
        let one_48 = f64::from(COARSE_SOURCE_FACTOR) * one_source;
        assert!(one_48 >= class, "one /48 reads {one_48} in a window");
    }
}
