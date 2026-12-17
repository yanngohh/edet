//! **The corridor service: what a node does about the corridors its ledger
//! holds.**
//!
//! A corridor to a partner chain is a row and a set of keys whose signatures
//! count as evidence about the partner (`edet_state::corridor`). The state
//! machine verifies evidence and nothing else; somebody has to go and ask the
//! partner, and put what it answered into a transaction. That is this task.
//! It runs on any node that holds a ledger with a corridor in it, a validator
//! or a follower, because it submits nothing a node may not: a forward, a
//! refusal, a settlement and the two updates arrive unsigned
//! (`bond::is_permissionless`), and a mirror is a pending entry
//! (`PendingPool::open_corridor`) that the beneficiary's own wallet signs.
//!
//! **Every poll, for each corridor that is open:**
//!
//! 1. *Mirror, forward, refuse.* Read the partner's line by the PAGE
//!    (`/corridor/<this chain>/sends?from=<n>&limit=<l>`,
//!    `corridor::SendsPage`): the numbers of the window the ledger has not
//!    handled (`corridor::unhandled_numbers`), in runs, each run from its
//!    first number. Every send on a page that is such a number is judged:
//!    where its refusal is due by the ledger's own rule
//!    (`corridor::refusal_due`: `k::CORRIDOR_WAIT_DAYS` calendar days past
//!    the later of the send and the day its number entered the window, a send
//!    the partner marked lost, or one that can never be mirrored or forwarded
//!    here) it joins the page's refusal, ONE `CorridorRefuse` carrying the
//!    page for every due number on it; a send routed on past this ledger is
//!    forwarded (`CorridorForward`, a crank, never a mirror entry); any other
//!    is offered to its beneficiary as a pending entry to sign. **A mirror and
//!    a forward carry the page they were found on where it is short, and a
//!    page of their own otherwise** (`SHARED_PAGE_ROWS`).
//! 2. *Settle.* Read the partner's record of this chain's sends in flight by
//!    the PAGE (`/corridor/<this chain>/mirrors?from=<n>&limit=<l>`,
//!    `corridor::MirrorsPage`), the numbers in flight in runs, and where a
//!    page names one of them mirrored or refused, submit ONE settlement
//!    carrying the page, which settles every one it names.
//! 3. *Set and confirm.* Read the partner's `/network/validators`; where more
//!    than two thirds of the RECORDED set attested it at a partner height past
//!    the recorded one (the smallest height the evidence counts,
//!    `corridor::height_min`), submit the update if its fingerprint is not the
//!    one recorded and the recorded validators who attested it hold more than
//!    a third of its power, and, when it is the one recorded, **submit it as
//!    a confirmation once the record is older than half its trusting period**
//!    (`corridor::confirm_due`), which renews it. An answer attested at or
//!    below the recorded height is set aside before the evidence is built
//!    (`set_aside_stale`), so a lagging validator never stands in it in place
//!    of the newer ones. **A record past its trusting period**
//!    (`corridor::trust_lapsed`) counts nothing the partner attests: the
//!    ledger refuses a mirror, a forward, a refusal, a settlement and a unit
//!    update on it (`ET-COR-017`), so this task reads and offers none of them
//!    and only the set (and the rate) until the set is read again.
//! 4. *Unit.* Read the partner's `/corridor/unit`; if more than two thirds of
//!    the recorded set attested a `v_base` other than the one recorded at a
//!    partner height past the one it was read at, and within the band of the
//!    one recorded (`corridor::unit_step_holds`), submit
//!    `CorridorPartnerUnit`, which divides the rate by the partner's factor.
//! 5. *Rate.* Read the partner's row for its corridor to us
//!    (`/corridors/<this chain>`) and keep the rate its ledger pays and its
//!    forwarding dial, where more than a third of the recorded set attested
//!    them (`attested_rate`): what this node serves beside its own rows as
//!    `partner_rate_ppb` and `partner_forwarding`
//!    (`serve::views::corridors_on`), its own word and nothing the ledger
//!    holds, so a wallet paying across can say about what arrives there and
//!    whether the partner carries a payment on. It submits nothing.
//!
//! **A route search** (`/corridor/route?to=<chain>&hops=<1|2>`,
//! `Service::route_to`) asks each configured partner's row for its corridor
//! to the destination (`/corridors/<chain>`), attested by more than a third of
//! the set this ledger records for it, and names the partners that hold an
//! open corridor to it with the forwarding dial on; each answer is cached
//! (`ROUTE_CACHE_SECS`). **At `hops=2`, where that finds no partner and this
//! ledger holds no corridor to the destination, it goes one partner deeper**:
//! it asks each partner's own node for its plain search
//! (`/corridor/route?to=<chain>`, so nothing recurses further), attested by
//! more than a third of the same recorded set, and names the pairs (partner,
//! next) where the partner's partner `next` forwards to the destination. The
//! answers are grouped by the chain ids they name and the rates are the word
//! of the attestation carried by the most power; the partner's node runs its
//! own search inside the read, so the read waits twice `READ_TIMEOUT`. A hint
//! of this depth is the partner's node's word; every hop is checked by its
//! own ledger when the send is forwarded.
//!
//! **Nothing a partner says is believed until its validators signed it.**
//! Every read carries a fresh nonce (`x-edet-attest-nonce`) and is sent to
//! every URL the operator configured for the partner; each answer's
//! `x-edet-attest` (and `x-edet-attest-prior`, a rotated validator's old key)
//! is verified against the set the LEDGER records, and the evidence is built
//! from the attestations that signed identical bytes, **each at the height its
//! own node answered at**: a node a few blocks behind the others vouches for
//! the same body and is pooled with them. More than a third of the recorded
//! power for a send, a mirror and a refusal, more than two thirds for a set and
//! a unit (`corridor::Quorum`). This is the wallet's rule
//! (`ui/wallet/src/lib/attest.ts`) applied by the node to the partner, and the
//! state checks it again in `apply`.
//!
//! **A page of sends and of mirrors is read as one of this ledger's
//! validators**: the partner serves those views to the validators of the set
//! it records for this chain and to the payment's parties, and to nobody else
//! (`serve::auth::CorridorReader`), so each such read carries a credential
//! signed with the consensus key the ledger names for this node now
//! (`attest::ReadSigner`). A node that validates for nobody signs none, the
//! partner answers it 404, and it says so.
//!
//! **The partner's URLs are the operator's, never the partner's.** A
//! cross-check whose peer list comes from the party being checked is
//! circular, so the only addresses this task ever asks are the ones
//! `config.toml` names, and nothing a partner serves adds to them.
//!
//! **Every duty is idempotent and bounded.** One envelope is in flight per
//! duty (the mempool and the outcome are asked before another is built), the
//! ledger is read again under the lock just before a submission, a pending
//! entry is one per number of the partner's line and replaced for its number
//! (never multiplied; at most a window of them per corridor, the pool's own
//! bound), and a poll reads at most `MAX_PAGES_PER_POLL` pages of the line
//! and `MAX_SETTLE_PAGES_PER_POLL` of the partner's record, opens at most
//! `MAX_OFFERS_PER_POLL` entries, submits at most `MAX_FORWARDS_PER_POLL`
//! forwards and `MAX_REFUSAL_PAGES_PER_POLL` refusals; every call to a
//! partner is bounded in time (`READ_TIMEOUT`) and in bytes
//! (`MAX_ANSWER_BYTES`), and no signature is verified under the node lock.
//! **The evidence an envelope carries is the smallest that clears the
//! quorum** (`assemble`): the attestations a transaction carries are checked
//! by every voter, so a service with ten agreeing validators sends four, or
//! seven for a set, and not ten.
//!
//! **Silence is not health.** A refusal is logged with its code and its
//! reason, once for as long as it stays the same and again every
//! `RELOG_AFTER`, so a corridor that does not move says why; a forward the
//! ledger refused for a reason a vote or a payment may mend is said once and
//! tried again after `FORWARD_RETRY`. What is normal and quiet is a partner
//! whose line ends before the numbers the ledger waits on (an empty page says
//! so); where some URLs answer and others fail, the faults are said once for
//! the page and not refused with `ET-COR-004` at every poll. What the service
//! remembers of a number is dropped once the ledger has handled it.
//!
//! **Its reads are its own**: a client that follows no redirect (a `3xx` is a
//! fault) and gives up after three seconds.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use edet_kernel::constants as k;
use edet_state::corridor::path_safe;

use crate::serve::Node;

mod acts;
mod judge;
mod partner;
mod read;
mod route;
mod service;
#[cfg(test)]
mod tests;

pub use judge::{
    attested_deep, attested_onward, attested_rate, judge_mirrors_page, judge_page, judge_row, runs_of, served_rate,
    served_set, served_unit, DeepHop, SendJudgement,
};
pub use read::{assemble, set_aside_stale, Answer, Refusal};
pub(crate) use read::{fresh_nonce, parse_attest};
pub use route::{route_on, route_reads, RouteAnswer, RouteVia};
pub use service::Service;

/// **The `[corridors]` table of `config.toml`.**
///
/// ```toml
/// [corridors]
/// poll_secs = 5
///
/// [corridors.partners]
/// "edet-partner" = ["http://a.example:7401", "http://b.example:7401"]
/// ```
///
/// Each partner is named by its chain id and holds the client URLs of its
/// validators' nodes, at least one and as many as the operator can reach: a
/// send is believed on more than a third of the partner's power, so one URL
/// is enough only for a partner whose one validator holds it all. Operator
/// supplied and never extended from anything a partner serves.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorridorsConfig {
    /// Seconds between two polls (default 5, at least 1).
    #[serde(default = "default_poll_secs")]
    pub poll_secs: u64,
    /// Partner chain id to its validators' client URLs.
    #[serde(default)]
    pub partners: BTreeMap<String, Vec<String>>,
}

fn default_poll_secs() -> u64 {
    5
}

impl Default for CorridorsConfig {
    fn default() -> Self {
        CorridorsConfig { poll_secs: default_poll_secs(), partners: BTreeMap::new() }
    }
}

impl CorridorsConfig {
    /// Nothing configured: the table is left out of a written `config.toml`.
    pub fn is_empty(&self) -> bool {
        self.partners.is_empty() && self.poll_secs == default_poll_secs()
    }

    /// Why this table cannot be run, one line for each fault, or none.
    ///
    /// A partner with no URL can never be asked, a URL that is neither
    /// `http://` nor `https://` cannot be read (the client speaks https to a
    /// partner behind a TLS proxy; nothing it checks rests on TLS, the
    /// evidence is the partner's signatures), and a chain id that is not
    /// URL-safe cannot be written into the path the partner attests (the
    /// signed path is the one on the wire, and the state holds it to
    /// `/corridor/<chain id>/sends?from=<n>&limit=<l>` byte for byte).
    pub fn faults(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (partner, urls) in &self.partners {
            if urls.is_empty() {
                out.push(format!("corridors.partners.{partner:?} names no URL"));
            }
            for url in urls {
                if !(url.starts_with("http://") || url.starts_with("https://")) {
                    out.push(format!("corridors.partners.{partner:?}: {url:?} is not an http(s) URL"));
                }
            }
            if !path_safe(partner) {
                out.push(format!("corridors.partners.{partner:?} is not a chain id a URL path can carry unescaped"));
            }
        }
        out
    }
}

/// The most pages of the partner's line one poll reads for one corridor: a
/// window of the line (`k::CORRIDOR_WINDOW`) is at most a few dozen pages
/// (`serve::views::SENDS_PAGE_BYTES`), so a poll covers it whole where the
/// partner serves honest pages, and a partner that cuts its pages short
/// costs a poll this many reads and no more.
pub const MAX_PAGES_PER_POLL: usize = 32;

/// The most entries one poll opens for one corridor: each is a read of the
/// partner where the page it was found on is not its evidence, and a
/// beneficiary's inbox fills no faster than this a poll.
pub const MAX_OFFERS_PER_POLL: usize = 256;

/// The most forwards one poll submits for one corridor: unsigned envelopes,
/// each a read of the partner where the page it was found on is not its
/// evidence, drawing on the corridor's own forward bucket at the ingress
/// (`core::TX_BUCKET_REFILL_PER_SEC`).
pub const MAX_FORWARDS_PER_POLL: usize = 64;

/// The most refusals one poll submits for one corridor, **each a page**: one
/// envelope refuses every number on its page whose refusal is due, so a flood
/// of a thousand silent sends is refused in a few dozen envelopes drawing on
/// the corridor's own bucket.
pub const MAX_REFUSAL_PAGES_PER_POLL: usize = 8;

/// The most pages of the partner's record of our line one poll reads for one
/// corridor to settle by: each page settles every send in flight it names
/// mirrored or refused, so a partner holding a thousand of ours is read a
/// few pages at a time, from a cursor.
pub const MAX_SETTLE_PAGES_PER_POLL: usize = 8;

/// **How long after the ledger refused a forward for a reason a vote or a
/// payment may mend** (`ET-COR-015`, `ET-COR-002`, `ET-COR-012`, a bond code)
/// the service builds it again, until the send's wait is over and it is
/// refused like any send: a refused crank is a block's slot, and a hub whose
/// onward corridor is shut would spend one a number every poll.
pub const FORWARD_RETRY: Duration = Duration::from_secs(60);

/// **A page of at most this many rows is the evidence of every number on
/// it** a mirror or a forward acts on; a number acted on from a wider page
/// carries a page of its own (`from=n&limit=1`). The one read stands behind
/// the few sends a corridor at rest sees in a poll, while in a flood an
/// envelope and an entry carry the row they are about and not the whole line,
/// which is what the ledger's blocks and a beneficiary's inbox pay for. A
/// refusal carries the page it was found on, whatever its width: it acts on
/// every due number the page names.
pub const SHARED_PAGE_ROWS: usize = 8;

/// Runs of the line's unhandled numbers parted by fewer handled ones than
/// this are read as one page (`runs_of`): a page row costs less than a read.
pub const RUN_GAP: u64 = 4;

/// The most bytes read of one partner answer. A send body is a few hundred
/// bytes and a validator set about ninety a validator; an envelope above
/// `block::MAX_TX_BYTES` could never be carried in a transaction anyway.
pub const MAX_ANSWER_BYTES: usize = 2 * crate::block::MAX_TX_BYTES;

/// **The most partners a route search asks** (`Service::route_to`), in id
/// order: each is a read of the partner, priced to the reader a page each
/// (`serve::http::route_cost`). A hub carries a corridor per community it
/// serves, and a regional hub's own search, asked by its spokes two deep,
/// has to reach the hub above it: a hundred and twenty-eight is a hub of a
/// hundred spokes with room, and a cold search from it is a whole read
/// bucket, answered from the cache for five minutes after.
pub const MAX_ROUTE_FANOUT: usize = 128;

/// **How long a partner's answer for a route search is kept**, by partner and
/// destination: a wallet asks the route again for every payment, and the
/// partner's dials move by a vote.
pub const ROUTE_CACHE_SECS: u64 = 300;

/// The most answers the route cache keeps: the destinations a reader names
/// are its own to choose, so the cache is a stock, bounded; the oldest goes
/// first. A hundred and twenty-eight destinations at the full fan-out.
const ROUTE_CACHE_ENTRIES: usize = 16_384;

/// **The most bytes a route cache holds** (`Weigh`), each cache apart: a
/// deeper answer is a partner's word, read up to `MAX_ANSWER_BYTES`, and every
/// chain it names that a path can carry is kept, so a partner whose answers
/// name hundreds of chains under ids up to `MAX_CHAIN_ID_LEN` would make each
/// entry heavy and the count bound alone a fraction of a gigabyte. Sixteen
/// MiB holds the whole count bound of honest answers, which name a few chains
/// each (a partner's own search asks at most `MAX_ROUTE_FANOUT`); the oldest
/// goes first.
const ROUTE_CACHE_BYTES: usize = 16 << 20;

/// What one cached answer costs beside the bytes its key and value name: the
/// map's node, the two strings' headers, the instant.
const ROUTE_ENTRY_BYTES: usize = 128;

/// How long the same refusal stays quiet before it is said again.
const RELOG_AFTER: Duration = Duration::from_secs(300);

/// **How long a corridor's loop rests before it is started again after a
/// panic in its duties**: the first rest, doubled at each panic that follows
/// within `RESTART_MAX` of the last start, up to `RESTART_MAX`. A duty that
/// panics on what the partner serves would otherwise panic every poll; a
/// loop that ran `RESTART_MAX` whole before it panicked rests the first again.
const RESTART_FIRST: Duration = Duration::from_secs(1);
const RESTART_MAX: Duration = Duration::from_secs(300);

/// How long after a pending entry disappears (signed, and so on its way to a
/// block, or declined) before the service opens another for the same number.
const REOPEN_AFTER: Duration = Duration::from_secs(30);

/// A pending entry is replaced once less than this much of its window is left:
/// a beneficiary signing a day later must still hold a window the ledger takes.
const KEEP_EPOCHS: u64 = k::MAX_TX_LIFETIME_EPOCHS / 2;

/// The window an unsigned transaction is submitted with: a few epochs, since
/// its evidence is only as good as the moment it was read.
const CRANK_WINDOW_EPOCHS: u64 = 3;

/// The path a partner lists its corridors at (`edet_view::disclose::corridors`);
/// one corridor's row is `/corridors/<partner>`.
pub const CORRIDORS_PATH: &str = "/corridors";

/// The path of a partner's row for its corridor to `chain`.
pub fn corridor_row_path(chain: &str) -> String {
    format!("{CORRIDORS_PATH}/{chain}")
}

/// **The partner's side of its corridor to US**, as more than a third of the
/// set this ledger records for it last attested it: its `rate_ppb` (its minor
/// units per one of ours, times 10^9), its `forwarding` dial (whether it
/// carries payments on to us), and the smallest partner height among the
/// attestations that carried them. The partner's dials, which this ledger
/// does not hold as state: a node's own word, served beside its own rows
/// (`/corridors`' `partner_rate_ppb` and `partner_forwarding`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartnerRate {
    pub rate_ppb: u64,
    pub forwarding: bool,
    pub height: u64,
}

/// The partner rates a node has seen, by partner chain id (`Node::partner_rates`).
pub type PartnerRates = Mutex<BTreeMap<String, PartnerRate>>;

/// Where the service says what it did not do. A test replaces it.
pub type Sink = Arc<dyn Fn(&str) + Send + Sync>;

/// How long the service waits for a partner's node to answer one read.
pub const READ_TIMEOUT: Duration = Duration::from_secs(3);

/// How long it waits for a partner's node to answer a route search
/// (`deep_route`): the node runs its own search inside the request.
pub const DEEP_READ_TIMEOUT: Duration = Duration::from_secs(2 * READ_TIMEOUT.as_secs());

/// How many pages of the partner's record of one corridor's sends are asked
/// at once.
pub const SETTLE_CONCURRENCY: usize = 4;

/// **A page of the partner's line this node's service read with evidence
/// that counted**: the number the partner's next send takes
/// (`SendsPage::next_send`), and when it was read. The metrics page's
/// corridor duty lag (`serve::CorridorGauge`): the partner's numbers this
/// ledger has not handled, and how long since the line was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineRead {
    pub next_send: u64,
    pub at: Instant,
}

/// Start the service on the node, or say why it did not start. A node with no
/// corridor configured starts nothing.
pub fn spawn(node: Arc<Node>, cfg: CorridorsConfig) -> Option<tokio::task::JoinHandle<()>> {
    if cfg.partners.is_empty() {
        return None;
    }
    let faults = cfg.faults();
    if !faults.is_empty() {
        for f in &faults {
            say!("corridors: not started: {f}");
        }
        return None;
    }
    let service = Arc::new(Service::new(node, cfg, Arc::new(|line: &str| say!("{line}"))));
    service.serve_routes();
    Some(tokio::spawn(async move { service.run().await }))
}

/// Lock a service mutex, taking the value of one a panicking task poisoned.
fn held<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
