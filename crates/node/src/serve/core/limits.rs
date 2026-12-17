//! The rate limits of the client surface: the token-bucket sizes of each door, the
//! coarse-source factors and the per-source keys they are keyed by.

use crate::block::SignedTx;
use crate::serve::ratelimit::SourceLimiter;

/// Token-bucket sizing for `/tx`: generous enough that a legitimate
/// burst of activity (a lively cluster, a lively wallet) never trips it, but
/// bounded so a single signer identity (or, for the permissionless cranks,
/// the shared anonymous bucket) cannot flood the mempool.
/// `pub(crate)` for the ingress probe in `serve::tests`, which asserts the
/// bucket's own guarantee — admissions never exceed capacity plus refill for
/// the time the flood took — rather than a request count that only throttles
/// on a machine fast enough.
pub(crate) const TX_BUCKET_CAPACITY: f64 = 64.0;
pub(crate) const TX_BUCKET_REFILL_PER_SEC: f64 = 16.0;
/// `/pending/sign`: a co-signer typically acts once or twice per
/// proposal, so a tighter bucket is fine.
pub(super) const PENDING_BUCKET_CAPACITY: f64 = 32.0;
pub(super) const PENDING_BUCKET_REFILL_PER_SEC: f64 = 8.0;
/// Token-bucket sizing for READS (`/members`, `/contracts`,
/// `/tx/check`, `/tx/digest`, and the rest of the read surface — see
/// `http::meter`). Reads answer anonymous callers by design, and an anonymous
/// caller has only its SOURCE to be keyed on (`source_key`: an IPv4 address,
/// or the IPv6 prefix holding the address), so that bucket is the source's.
/// **A read that carries a credential which verifies is its member's** and
/// spends a bucket of this size keyed on the member
/// (`NodeCore::allow_member_read_cost`, `auth::bill_signed_read`): NAT and
/// shared-office egress put many members behind one address, and they are not
/// one party. Sized generously above `TX_BUCKET_CAPACITY`/`PENDING_BUCKET_
/// CAPACITY`: a wallet reads its queue at every poll and the ledger views
/// (a page each of `/members` and `/contracts`, `/proposals`, `/params`, its
/// member) where `/network`'s `moved_at` says a block wrote them, no oftener
/// than a floor each and at least every 30 s (`ui/wallet/src/lib/node.ts::
/// pollActive`): 20 tokens at a poll that reads all of it, about 4.2 a second
/// while the ledger moves at every poll, so a member's three devices polling
/// in the foreground stay inside the refill — but still bounded, so a scripted
/// loop hammering `/members` or `/contracts` (full-state serialization, cost
/// growing with community size) cannot turn one anonymous source, or one
/// member, into a standing DoS. A member's devices share its bucket.
/// `pub(crate)` because the replay window's per-member share is sized above
/// what this budget admits (`replay::MAX_PER_MEMBER`).
pub(crate) const READ_BUCKET_CAPACITY: f64 = 120.0;
pub(crate) const READ_BUCKET_REFILL_PER_SEC: f64 = 30.0;
/// The signature checks a source whose read budget is spent may still force
/// (`NodeCore::claim_gate`): a read that names a recorded partner key, or
/// carries a viewer credential, is verified before it is priced, and a source
/// with tokens pays for the attempt out of them, as for any read. Past its
/// tokens it has this many failed checks and then one a second; a check that
/// verifies spends none of it.
pub(crate) const CLAIM_ALLOWANCE_CAPACITY: f64 = 16.0;
pub(crate) const CLAIM_ALLOWANCE_REFILL_PER_SEC: f64 = 1.0;
/// Token-bucket sizing for the DRY RUN behind `/tx/check`. A party's call
/// verifies up to `http::MAX_SIGNERS` claimed signatures and copies the WHOLE
/// ledger before it executes (`views::check_tx_prepare`) — off the node lock,
/// from the copy the generation's first read or dry run took under it
/// (`NodeCore::generation_copy`) — a cost that grows with the ledger where the
/// read price is flat. The token is taken before either. Keyed on the
/// authenticated viewer and never the address: a member behind many
/// addresses holds one bucket, a member behind a shared one is not throttled
/// by its neighbours, and a member is a seated row, a stock priced in the
/// cut, so the count of buckets is bounded by backing. Sized for a wallet's
/// decision round over its pending pool and a harness's epoch bisection, a
/// dozen or two in a burst, and nothing like the thirty copies a second the
/// read bucket alone let one key take.
/// The bucket bounds one party's rate and not how many parties ask in the same
/// second: the dry runs and cold capacity pages executing at once are bounded
/// node-wide by `Config::dry_run_permits` (`Node::heavy_permit`).
pub(crate) const DRY_RUN_BUCKET_CAPACITY: f64 = 32.0;
pub(crate) const DRY_RUN_REFILL_PER_SEC: f64 = 8.0;
/// Token-bucket sizing for the GOSSIP surface (`/p2p/*`), priced like `/tx`, by
/// the signers a body can carry (`http::read_cost`). **A post a validator of
/// the set signed spends that validator's own bucket of this size**
/// (`NodeCore::allow_validator_gossip_cost`, `p2p::admit`), wherever it comes
/// from, and anything else, a post with no credential or one that does not
/// check out, spends its source's (`allow_gossip_cost`). A validator relays
/// every transaction and co-signature its own members submit, so it is not
/// held to one client's read rate: 256 tokens a second is about a hundred
/// two-signer envelopes a second from one validator, a burst of 1,024 about
/// four hundred — most of a full block (`block::MAX_TXS_PER_BLOCK`). And it is
/// held to a rate all the same: an envelope of `MAX_SIGNERS` costs five
/// tokens, so one validator buys at most about 1,600 curve operations a
/// second, off the node lock. `pub(crate)` because a validator's share of the
/// `/p2p/*` replay window is sized above what this admits
/// (`replay::MAX_PER_VALIDATOR`).
pub(crate) const GOSSIP_BUCKET_CAPACITY: f64 = 1024.0;
pub(crate) const GOSSIP_REFILL_PER_SEC: f64 = 256.0;

/// **The /48 holding an IPv6 source keeps a read and a gossip bucket of its
/// own, this many times one source's, unless the operator names another
/// factor** (`Config::ipv6_coarse_factor`, `--ipv6-coarse-factor`; `source_key`'s
/// `coarse`, `ratelimit::SourceLimiter`), charged beside the source's own: a
/// request spends in both or is refused by either.
///
/// A /48 is what a tunnel broker or a hoster routinely hands one customer:
/// 65,536 /64s, each a fresh bucket of its own, so keyed on the /64 alone its
/// holder read at 65,536 subscribers' rate, bounded only by
/// `RATE_LIMIT_MAX_KEYS` buckets at a full capacity each. Behind the /48's
/// bucket it reads at the factor's /64s' rate and burst however it spreads —
/// at 32, a burst of 3,840 tokens, 480 pages of a listing, and 120 pages a
/// second after it — and it keeps about the factor's /64 buckets below
/// capacity at once, where wedging a table takes `RATE_LIMIT_MAX_KEYS` of them.
///
/// **The cost is every anonymous reader inside one /48 sharing that
/// bucket** (a read a member signs spends that member's own,
/// `auth::bill_signed_read`): a provider placing many subscribers in one /48,
/// as a mobile carrier handing each handset a /64 does, throttles their
/// unsigned reads together. A member's wallet spends its address's bucket
/// only on what no member's bucket takes: `/network`, once a poll, and the
/// corridors with its sends across them (`http::takes_credential`), every ten
/// seconds (`ui/wallet/src/lib/node.ts::pollActive`): about 1.4 tokens a
/// second. A device whose key holds no account yet has no bucket of a
/// member's to spend, so its listings are read unsigned and its key's two
/// reads a poll (`/whois`, its queue by key) are charged to the address too:
/// about 5.6 tokens a second while the ledger moves at every poll and 3.4
/// while it stands still. At 32 a /48 carries about 170 of those polling at
/// once: a town's newcomers on one carrier's /48. An operator whose readers
/// crowd one /48
/// further raises it, up to `MAX_IPV6_COARSE_FACTOR`; one who sees a /48 read
/// past what it should lowers it, down to `MIN_IPV6_COARSE_FACTOR`.
pub const COARSE_SOURCE_FACTOR: u16 = 32;

/// The smallest coarse factor an operator may name: a /48 at two sources'
/// worth still reads beside two /64s at their full rate.
pub const MIN_IPV6_COARSE_FACTOR: u16 = 2;

/// The largest coarse factor an operator may name: 256 sources' worth, a
/// /48's burst of 30,720 tokens (3,840 pages), still a bounded count.
pub const MAX_IPV6_COARSE_FACTOR: u16 = 256;

/// **Buckets one limiter's table tracks** before it sweeps the full ones and
/// then refuses a newcomer (`RateLimiter::sweep_full`). The source-keyed
/// budgets hold two tables of this size each, the sources' and the /48s'
/// (`ratelimit::SourceLimiter`). Holding a table full is holding this many
/// buckets below capacity at once, each charged at least its refill
/// continuously; behind a /48's bucket a holder keeps about the coarse factor
/// of its /64s there, so wedging the sources' table takes about 10,000 over
/// the factor /48s spending without pause — 313 at the default 32, 5,000 at
/// 2, 40 at 256 — and the /48s' table 10,000; keyed on the /64 alone, one
/// /48's 65,536 budgets would do it.
pub(super) const RATE_LIMIT_MAX_KEYS: usize = 10_000;

/// The read surface's per-source budgets, a /48 bucket at `factor` sources'.
pub(super) fn read_limiter(factor: u16) -> SourceLimiter {
    SourceLimiter::new(READ_BUCKET_CAPACITY, READ_BUCKET_REFILL_PER_SEC, RATE_LIMIT_MAX_KEYS, f64::from(factor))
}

/// The failed partner-key claims a spent source may still force, a /48 bucket
/// at `factor` sources' (`CLAIM_ALLOWANCE_CAPACITY`).
pub(super) fn claim_limiter(factor: u16) -> SourceLimiter {
    SourceLimiter::new(CLAIM_ALLOWANCE_CAPACITY, CLAIM_ALLOWANCE_REFILL_PER_SEC, RATE_LIMIT_MAX_KEYS, f64::from(factor))
}

/// The gossip surface's per-source budgets, a /48 bucket at `factor` sources'.
pub(super) fn gossip_limiter(factor: u16) -> SourceLimiter {
    SourceLimiter::new(GOSSIP_BUCKET_CAPACITY, GOSSIP_REFILL_PER_SEC, RATE_LIMIT_MAX_KEYS, f64::from(factor))
}

/// The IPv6 prefix one per-source budget covers unless the operator names
/// another (`Config::ipv6_source_prefix`): the /64 a subscriber is assigned at
/// the least, and the finest prefix offered.
pub const DEFAULT_IPV6_SOURCE_PREFIX: u8 = 64;

/// The coarsest IPv6 prefix an operator may key a budget on: a /48, the most a
/// provider ordinarily assigns one customer.
pub const MIN_IPV6_SOURCE_PREFIX: u8 = 48;

/// **Whose per-source budget a request spends**: an IPv4 address as it is, an
/// IPv6 address by the prefix that holds it, and an IPv4-mapped IPv6 address
/// as the IPv4 address it maps. Reads are anonymous by design, so there is no
/// signer identity to key on the way `tx_rate_key` does for `/tx` — the
/// network-perimeter identity is the only one available, and it is only a
/// bound where nobody can multiply it for free.
///
/// **An IPv6 address is not a party; its prefix is.** A subscriber is assigned
/// a /64 at the least, so keyed on the whole address one ordinary host holds
/// 2^64 fresh buckets of `READ_BUCKET_CAPACITY` tokens each, and the read
/// budget — the only bound on anonymous full-page reads — is off. Keyed on the
/// /64 the host holds one. A provider handing a customer a /56 or a /48 gives
/// it 256 or 65,536 /64s, which is why the prefix is the operator's to coarsen
/// (`v6_prefix`, from `DEFAULT_IPV6_SOURCE_PREFIX` down to
/// `MIN_IPV6_SOURCE_PREFIX`, clamped there): a coarser key merges more
/// neighbours into one bucket, and nothing finer than a /64 is offered.
///
/// **And the /48 holding it spends a second bucket beside it** (`coarse`, the
/// coarse factor times as large, `COARSE_SOURCE_FACTOR` unless the operator
/// names another): coarsening is the operator's
/// answer once a dodge is seen, and a /48 is handed out routinely enough that
/// its 65,536 /64s are bounded without waiting for one. A prefix keyed at the
/// /48 itself is its own coarse key, so it spends one bucket; an IPv4 address
/// keeps one bucket.
///
/// A mapped address is an IPv4 client a dual-stack socket or a proxy wrote in
/// IPv6 form; keyed apart, it would be a second bucket for the same client.
/// The two kinds of key never collide: an IPv4 key is four bytes, an IPv6 one
/// sixteen.
pub(crate) fn source_key(ip: std::net::IpAddr, v6_prefix: u8) -> Source {
    let v6 = match ip {
        std::net::IpAddr::V4(v4) => return Source { fine: v4.octets().to_vec(), coarse: None },
        std::net::IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => return Source { fine: v4.octets().to_vec(), coarse: None },
            None => u128::from(v6),
        },
    };
    let prefix = |bits: u8| (v6 & (u128::MAX << (128 - u32::from(bits)))).to_be_bytes().to_vec();
    let bits = v6_prefix.clamp(MIN_IPV6_SOURCE_PREFIX, DEFAULT_IPV6_SOURCE_PREFIX);
    Source { fine: prefix(bits), coarse: (bits > MIN_IPV6_SOURCE_PREFIX).then(|| prefix(MIN_IPV6_SOURCE_PREFIX)) }
}

/// Whose per-source budgets a request spends (`source_key`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Source {
    /// The source's own bucket: an IPv4 address, or the IPv6 prefix of the
    /// operator's length (`Config::ipv6_source_prefix`) holding the address.
    pub(crate) fine: Vec<u8>,
    /// The /48 holding an IPv6 address keyed finer than that, whose bucket
    /// every source inside it shares; `None` for IPv4 and for a /48 key.
    pub(crate) coarse: Option<Vec<u8>>,
}

/// Rate-limit key for a submitted transaction: the first signer in CANONICAL
/// order — the smallest member id among the keys that resolve, the same order
/// the bond gate bills in — or a single shared bucket for the permissionless
/// cranks (which carry none) — still bounded, just not attributable to one
/// identity. **The corridor cranks are the exception**: each (a refusal, a
/// settlement, a set update, a unit update and a forward) is keyed on its kind
/// and its partner, so junk aimed at one corridor's refusals spends that
/// corridor's bucket and not the shared one the node's own envelopes for
/// every other corridor (and the other cranks) draw on, and a hub's forwards
/// of one partner's sends starve neither that corridor's refusals nor another
/// partner's forwards.
///
/// Canonical rather than envelope order for the reason `bond::payers` gives:
/// envelope order is chosen by whoever assembles the transaction, so a bucket
/// keyed on it is a bucket the assembler chooses to drain. A signer that
/// resolves to no member falls back to the raw key, which is a bucket only its
/// holder can fill; so does a key a guardian rotation retired, which names its
/// account and signs for nobody.
pub(super) fn tx_rate_key(state: &edet_state::State, tx: &SignedTx) -> Vec<u8> {
    if tx.signers.is_empty() {
        let (kind, partner) = match &tx.tx {
            edet_state::Tx::CorridorRefuse { partner, .. } => ("refuse", Some(partner)),
            edet_state::Tx::CorridorSettle { partner, .. } => ("settle", Some(partner)),
            edet_state::Tx::CorridorSetUpdate { partner, .. } => ("set", Some(partner)),
            edet_state::Tx::CorridorPartnerUnit { partner, .. } => ("unit", Some(partner)),
            edet_state::Tx::CorridorForward { partner, .. } => ("forward", Some(partner)),
            _ => ("", None),
        };
        if let Some(partner) = partner {
            return format!("__crank__:corridor:{kind}:{partner}").into_bytes();
        }
    }
    let canonical = tx
        .signers
        .iter()
        .filter_map(|k| {
            state
                .member_of_key(k)
                .filter(|id| state.members.get(id).is_some_and(|m| m.has_key(k)))
                .map(|id| (id, k))
        })
        .min_by_key(|(id, _)| *id)
        .map(|(_, k)| k.to_vec());
    canonical
        .or_else(|| tx.signers.first().map(|k| k.to_vec()))
        .unwrap_or_else(|| b"__crank__".to_vec())
}
