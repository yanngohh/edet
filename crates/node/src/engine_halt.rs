//! **The engine's safety hang is this node's halt.**
//!
//! A validator's consensus log is what keeps it from signing two votes for
//! one step: every message it signs is appended and fsynced before it is
//! sent, and a restart replays the log instead of deciding afresh. Upstream
//! treats a failure of that log as a SAFETY failure: a write or flush that
//! fails, a log thread that panics, an entry that will not decode or will not
//! re-apply at replay, and a replay that re-derives a vote or a proposal other
//! than the one the log records (`ReplayDivergence`, `REPLAY_DIVERGED`), whose
//! signature would be this node's second for one step. It hangs the task,
//! which then publishes nothing, and it casts `NodeMsg::SafetyFailure`. The
//! node supervisor stops every actor and keeps the process alive for an
//! operator, because an automatic restart could replay a log that lost a vote
//! already sent, or one that diverges again. After a failed fsync the pages
//! that were "written" may never reach the disk.
//!
//! Seen from here, that hang is the engine's channel closing. Left alone,
//! `engine_malachite::run` would return `Ok`, the process would exit 0, and
//! every supervisor would read a clean shutdown. So this module watches for
//! the supervisor's own line, `Safety-critical failure detected`, raised
//! before it stops anything. It halts the replica (every read answers 503,
//! `HaltCause::ConsensusLog`), and `run` then hangs as upstream does rather
//! than return. A channel that closes WITHOUT that line is the other path
//! upstream has: an actor failed or terminated, which it stops the node for
//! so that an orchestrator restarts it. `run` returns an error for that. A
//! channel closed by `EdetNodeHandle::shutdown` is neither.
//!
//! The line is upstream's text, so
//! `the_safety_failure_line_is_one_upstream_raises` reads the pinned source,
//! and a repin that renames it goes red. The layer has its own filter, so no
//! `RUST_LOG` can hide the line from it. `EdetApp::start` refuses to run
//! consensus in a process where it is not installed.
//!
//! The probes are `tests/malachite_wal.rs`, a real append failure
//! (`/dev/full` swapped under the log) under a running validator, after which
//! nothing is published, the node halts with the reason and the app loop does
//! not return; and `engine_malachite`'s
//! `a_closed_engine_channel_ends_the_node_by_why_it_closed`.
//!
//! **A certified block this node refused is its halt too, and an exit.** A
//! validator whose clock is more than `block::MAX_FUTURE_SKEW_SECS` behind a
//! block's time, or whose ledger diverged from the set's (an app-hash
//! mismatch), answers `Invalid` to the block the quorum decides. Upstream does
//! not decide over that verdict and does not stop either: when the block and
//! its certificate arrive by sync it logs `Commit certificate for invalid
//! value from Sync` and returns, and consensus is blocked until the process
//! restarts. Seen from here that is silence — no `Decided`, the replica not
//! halted, `/health` ok and every read served from a ledger that stopped. So
//! the watch reads that line too (`DIVERGED`): the replica halts
//! (`HaltCause::Diverged`, every read 503), `HALT:` is logged, and `run`
//! returns an error, so the process exits non-zero. Unlike the safety hang
//! nothing here is unsound to restart: the consensus log is intact, a restart
//! replays it, and the node rejoins once its clock is right or halts again on
//! a real divergence. A clock AHEAD never comes here: the bound from below
//! (`block::time_is_fresh`) is asked of a live proposal alone, so a validator
//! running fast refuses live blocks, says so, and follows by sync
//! (`tests/malachite_halt.rs`).
//!
//! Only the `Sync` origin halts. The same line with `Consensus` is what a
//! RESTARTED node logs when its replayed log holds the verdict the previous
//! process gave: upstream re-screens the synced value next, and a `Valid`
//! answer then decides (`Invalid` is upgraded, never the reverse). Halting on
//! it would halt a node whose clock was fixed, at every restart.
//! `the_divergence_line_is_one_upstream_raises` reads both facts off the
//! pinned source; `tests/malachite_clock.rs` walks a slow validator through the
//! halt, the exit and the rejoin.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::filter::{filter_fn, EnvFilter};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::Layer;

/// The target of every upstream engine event: the crate's library name, which
/// is its package name with `-` as `_`.
const ENGINE_TARGET: &str = "arc_malachitebft_engine";

/// The target of the consensus core's events (`arc-malachitebft-core-consensus`),
/// where `maybe_sync_decision` raises `DIVERGED`.
const CONSENSUS_TARGET: &str = "arc_malachitebft_core_consensus";

/// The node supervisor's line on entering its safety hang
/// (`engine/src/node.rs`), with the reason in a `reason` field.
pub const SAFETY_FAILURE: &str = "Safety-critical failure detected";

/// The consensus core's line when a commit certificate decides a value this
/// node's application answered `Invalid` (`core-consensus/src/handle/sync.rs`,
/// `maybe_sync_decision`); the origin of the verdict follows it.
pub const INVALID_CERTIFIED: &str = "Commit certificate for invalid value from";

/// That line for a verdict this node gave a SYNCED value, in this process:
/// consensus is blocked until the process restarts.
pub const DIVERGED: &str = "Commit certificate for invalid value from Sync";

/// The target of the network layer's events (`arc-malachitebft-network`).
const NETWORK_TARGET: &str = "arc_malachitebft_network";

/// The network layer's line on every connection it establishes (TRACE),
/// naming the peer id after it.
pub const CONNECTED: &str = "Connected to ";

/// Its line on a peer's identity (INFO), naming the peer id after it: the
/// one a peer that completes the handshake always raises, whatever level the
/// first is compiled at.
pub const IDENTIFIED: &str = "Received identity from ";

/// The target of the discovery layer's events (`arc-malachitebft-discovery`),
/// where upstream's `persistent_peers_only` gate refuses a peer.
const DISCOVERY_TARGET: &str = "arc_malachitebft_discovery";

/// The gate's line (WARN) when it refuses a peer at its identity exchange,
/// with the peer id in a `peer` field.
pub const REFUSED: &str = "Rejecting connection from non-persistent peer as persistent_peers_only mode is on";

/// The discovery layer's line (DEBUG) when a connection is established
/// INBOUND, with the connection's id in a `connection_id` field: the one
/// line that says which way a connection came.
pub const ACCEPTED: &str = "Accepted incoming connection from peer (inbound)";

/// The network layer's line (DEBUG) when an established connection closes,
/// naming its id after `connection_id=`.
pub const CLOSED: &str = "SwarmEvent::ConnectionClosed: ";

/// How long established inbound connections may outnumber the set before the
/// node says so.
pub const INBOUND_OVER: Duration = Duration::from_secs(30);

/// The consensus core's text when replaying the log re-derives a vote or a
/// proposal other than the one recorded (`Error::ReplayDivergence`). It
/// reaches the supervisor's line inside the safety failure's `reason`.
pub const REPLAY_DIVERGED: &str = "that does not match the recorded one";

/// Unlisted peer ids named in the log, after which they are counted.
const UNLISTED_NAMED: usize = 64;

/// **Every peer id that reaches the consensus port and is neither a
/// validator the ledger names nor a peer the operator configured**, named
/// and counted (`unlisted_peers`).
///
/// Upstream refuses such a peer once it identifies itself
/// (`persistent_peers_only`, which `load_config` turns on), and only then:
/// the transport handshake comes first and gossip flows while the identity
/// exchange runs, and a peer that withholds its identity is never refused,
/// answered every sync request with every amount in the clear on a sealed
/// chain (`tests/malachite_disclosure.rs`). So the boundary is the operator's
/// firewall (`doc/runbook.md`, section 1), and this is what says when the
/// firewall let one through: a `WARN` line for each of the first
/// `UNLISTED_NAMED` ids, a count beyond.
static UNLISTED: Mutex<Option<std::collections::BTreeSet<String>>> = Mutex::new(None);
static UNLISTED_SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The peer ids this node expects at its consensus port: the validators the
/// ledger names for the next height and the configured peers
/// (`engine_malachite::part_sources`), kept current by the consensus loop.
static LISTED: Mutex<Option<std::collections::BTreeSet<String>>> = Mutex::new(None);

/// **Validators the ledger names that the gate refused**, each named once.
/// The gate admits the peers `config.toml` names, read at boot, and nothing
/// the ledger seats afterwards: a validator seated while this node runs is
/// refused until this node adds it (`malachite add-peer`) and restarts, and
/// this is the line that says so.
static REFUSED_LISTED: Mutex<Option<std::collections::BTreeSet<String>>> = Mutex::new(None);

/// **The inbound connections established on the consensus port**, by
/// connection id, opened by `ACCEPTED` and closed by `CLOSED`. A validator
/// expects one from each peer that dials it, so more than the set holds is a
/// peer that completed the handshake and holds a place without identifying
/// itself: the pinned upstream gives the application no way to close it, so
/// the node says so (`watch_inbound`).
static INBOUND: Mutex<Inbound> = Mutex::new(Inbound::new());

struct Inbound {
    open: BTreeSet<String>,
    over_since: Option<Instant>,
    warned: bool,
}

impl Inbound {
    const fn new() -> Self {
        Self { open: BTreeSet::new(), over_since: None, warned: false }
    }

    /// One look at the count against what the set holds: `Some(open)`, once
    /// per stretch, when it has been above `expected` for `INBOUND_OVER`.
    /// Back at or under, the stretch ends and the next may be reported.
    fn judge(&mut self, now: Instant, expected: usize) -> Option<usize> {
        let open = self.open.len();
        if open <= expected {
            self.over_since = None;
            self.warned = false;
            return None;
        }
        let since = *self.over_since.get_or_insert(now);
        if self.warned || now.saturating_duration_since(since) < INBOUND_OVER {
            return None;
        }
        self.warned = true;
        Some(open)
    }
}

static INSTALLED: AtomicBool = AtomicBool::new(false);
static STOPPING: AtomicBool = AtomicBool::new(false);
static FAILURE: Mutex<Option<String>> = Mutex::new(None);
static DIVERGENCE: Mutex<Option<Divergence>> = Mutex::new(None);
static DIVERGED_SIGNAL: OnceLock<tokio::sync::watch::Sender<bool>> = OnceLock::new();

type Hook = Box<dyn Fn(&str) + Send + Sync>;
static HOOK: OnceLock<Mutex<Option<Hook>>> = OnceLock::new();

type DivergenceHook = Box<dyn Fn(&Divergence) + Send + Sync>;
static DIVERGENCE_HOOK: OnceLock<Mutex<Option<DivergenceHook>>> = OnceLock::new();

/// A block the quorum certified and this node refused, as upstream named it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Divergence {
    /// The height upstream named, when its field parses.
    pub height: Option<u64>,
    /// Upstream's line with its fields, for the operator's log.
    pub line: String,
}

/// What a running node does when its engine hangs: halt its replica. Set by
/// `EdetApp::start`; a process runs one validator.
pub fn on_safety_failure(hook: Hook) {
    *HOOK.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()) = Some(hook);
}

/// The reason the engine gave for its safety hang, once it has hung.
pub fn safety_failure() -> Option<String> {
    FAILURE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// What a running node does when the quorum certifies a block it refused:
/// halt its replica (`HaltCause::Diverged`). Set by `EdetApp::start`.
pub fn on_divergence(hook: DivergenceHook) {
    *DIVERGENCE_HOOK
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(hook);
}

/// The certified block this node refused, once upstream has said so.
pub fn divergence() -> Option<Divergence> {
    DIVERGENCE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn diverged_signal() -> &'static tokio::sync::watch::Sender<bool> {
    DIVERGED_SIGNAL.get_or_init(|| tokio::sync::watch::channel(false).0)
}

/// Resolves once the quorum has certified a block this node refused, at
/// once if it already has. Cancel-safe: `run` asks afresh on every message.
pub async fn diverged() -> Divergence {
    let mut changed = diverged_signal().subscribe();
    loop {
        if let Some(d) = divergence() {
            return d;
        }
        // The sender is a static and never drops, so this only ever waits.
        let _ = changed.changed().await;
    }
}

/// Record a divergence, halt through the hook and wake `run`. The first one
/// stands: upstream may repeat the line for a height it asks again.
fn raise_divergence(d: Divergence) {
    {
        let mut held = DIVERGENCE.lock().unwrap_or_else(|e| e.into_inner());
        if held.is_some() {
            return;
        }
        *held = Some(d.clone());
    }
    let at = d.height.map_or_else(|| "a height".to_string(), |h| format!("height {h}"));
    say!(
        "HALT: the validators certified {at} and this node's own check refused the block ({}). Either its clock is \
         more than {} s behind the block's time (doc/runbook.md, \"Clocks\") or its ledger diverged from the set's \
         (\"A certified block this node cannot commit\"). It commits nothing further, answers every read with 503 \
         and exits; a restart replays the consensus log and rejoins once the clock is right, or halts here again on \
         a real divergence.",
        d.line,
        crate::block::MAX_FUTURE_SKEW_SECS
    );
    if let Some(hook) = DIVERGENCE_HOOK
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        hook(&d);
    }
    diverged_signal().send_replace(true);
}

/// The peer ids this node expects at its consensus port now. Set before the
/// engine starts and at every commit; until it is first set nothing is
/// called unlisted.
pub fn listed(peers: impl IntoIterator<Item = String>) {
    *LISTED.lock().unwrap_or_else(|e| e.into_inner()) = Some(peers.into_iter().collect());
}

/// **How many peers reached the consensus port unlisted**: distinct peer ids
/// for the first `UNLISTED_NAMED`, connections after them. What the node's
/// `/network` view should serve beside its peer count.
pub fn unlisted_peers() -> u64 {
    UNLISTED_SEEN.load(Ordering::SeqCst)
}

/// A peer id upstream says connected or identified: named and counted when
/// nobody listed it.
fn peer_seen(id: &str) {
    let listed = LISTED.lock().unwrap_or_else(|e| e.into_inner());
    if listed.as_ref().is_none_or(|set| set.contains(id)) {
        return;
    }
    drop(listed);
    let mut named = UNLISTED.lock().unwrap_or_else(|e| e.into_inner());
    let named = named.get_or_insert_with(Default::default);
    if named.contains(id) {
        return;
    }
    let seen = UNLISTED_SEEN.fetch_add(1, Ordering::SeqCst) + 1;
    if named.len() < UNLISTED_NAMED {
        named.insert(id.to_owned());
        say!(
            "WARN: peer {id} reached the consensus port and is neither a validator the ledger names nor a configured \
             peer: it is refused once it identifies itself, and until then, or for good if it never does, it is \
             served every block, amounts in the clear on a sealed chain. The firewall should not let it in \
             (doc/runbook.md, section 1); {seen} unlisted so far"
        );
    } else if seen.is_power_of_two() {
        say!("WARN: {seen} unlisted peers have reached the consensus port; further ones are counted, not named");
    }
}

/// An inbound connection upstream says is established.
fn inbound_opened(id: &str) {
    INBOUND.lock().unwrap_or_else(|e| e.into_inner()).open.insert(id.to_owned());
}

/// A connection upstream says closed: inbound or not, it leaves the count.
fn inbound_closed(id: &str) {
    INBOUND.lock().unwrap_or_else(|e| e.into_inner()).open.remove(id);
}

/// What `watch_inbound` says, if it is time: `(open, expected)` once per
/// stretch in which established inbound connections have outnumbered the set
/// for `INBOUND_OVER`. The set is what `listed` names, this node among them,
/// of which at most all but itself dial it.
fn inbound_over(now: Instant) -> Option<(usize, usize)> {
    let expected = {
        let listed = LISTED.lock().unwrap_or_else(|e| e.into_inner());
        listed.as_ref()?.len()
    };
    let open = INBOUND.lock().unwrap_or_else(|e| e.into_inner()).judge(now, expected)?;
    Some((open, expected))
}

/// How often the count is looked at. The thirty seconds of `INBOUND_OVER`
/// are measured between looks, so the WARN comes within one look of them.
pub const INBOUND_LOOK: Duration = Duration::from_secs(5);

/// **Say so when established inbound connections outnumber the set for
/// `INBOUND_OVER`.** Looked at on a timer of its own, not at a commit: the
/// validator this exists for is the one whose places the silent connections
/// fill, and it hears no proposals and commits nothing, so a look at a commit
/// would never come in the very condition it names.
fn say_inbound_over(over: Option<(usize, usize)>) {
    if let Some((open, expected)) = over {
        say!(
            "WARN: {open} established inbound connections on the consensus port for {} s, against {expected} \
             peers expected: somebody completes the handshake and holds a place without identifying itself. The \
             pinned upstream offers this node no way to close such a connection, so the firewall is the remedy \
             (doc/runbook.md, section 1)",
            INBOUND_OVER.as_secs()
        );
    }
}

/// The task that looks at the count every `INBOUND_LOOK`, ended with the
/// handle: the consensus loop holds it for as long as it runs.
pub struct InboundWatch(tokio::task::JoinHandle<()>);

impl Drop for InboundWatch {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Start looking at the count on the runtime this is called from.
pub fn watch_inbound() -> InboundWatch {
    InboundWatch(tokio::spawn(look_at_inbound(INBOUND_LOOK, Instant::now, say_inbound_over)))
}

/// Every `period`, read the clock and report what `inbound_over` finds. The
/// clock and the report are the caller's so a probe supplies its own.
async fn look_at_inbound(
    period: Duration,
    mut clock: impl FnMut() -> Instant,
    mut report: impl FnMut(Option<(usize, usize)>),
) {
    let mut every = tokio::time::interval(period);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        report(inbound_over(clock()));
    }
}

/// The connection id a close line names, if it is the network layer's.
fn closed_connection(message: &str) -> Option<&str> {
    let rest = message.strip_prefix(CLOSED)?;
    let tail = &rest[rest.find("connection_id=")? + "connection_id=".len()..];
    let end = tail.find([',', ' ']).unwrap_or(tail.len());
    Some(&tail[..end]).filter(|id| !id.is_empty())
}

/// A peer id the gate refused: named when the ledger names it as a validator,
/// which only a configured entry admits. A stranger was named when it
/// reached the port (`peer_seen`).
fn peer_refused(id: &str) {
    let listed = LISTED.lock().unwrap_or_else(|e| e.into_inner());
    if !listed.as_ref().is_some_and(|set| set.contains(id)) {
        return;
    }
    drop(listed);
    let mut named = REFUSED_LISTED.lock().unwrap_or_else(|e| e.into_inner());
    let named = named.get_or_insert_with(Default::default);
    if named.len() >= UNLISTED_NAMED || !named.insert(id.to_owned()) {
        return;
    }
    say!(
        "WARN: validator peer {id} was refused at the consensus port: the ledger names it and this node's \
         config.toml does not. It is let in once this node adds it (`malachite add-peer --peer \
         ADDRESS/p2p/{id}`) and restarts (doc/runbook.md, section 9)"
    );
}

/// The validators the gate refused so far, for a test.
#[cfg(test)]
pub(crate) fn refused_validators() -> Vec<String> {
    REFUSED_LISTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|set| set.iter().cloned().collect())
        .unwrap_or_default()
}

/// The peer id a network line names, if it is one of the two the watch reads.
fn named_peer(message: &str) -> Option<&str> {
    let rest = message.strip_prefix(CONNECTED).or_else(|| message.strip_prefix(IDENTIFIED))?;
    let end = rest.find([' ', ':']).unwrap_or(rest.len());
    Some(&rest[..end]).filter(|id| !id.is_empty())
}

/// A peer-count line's state as a fresh process has it, for a test.
#[cfg(test)]
pub(crate) fn reset_unlisted_for_test() {
    *LISTED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *UNLISTED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *REFUSED_LISTED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *INBOUND.lock().unwrap_or_else(|e| e.into_inner()) = Inbound::new();
    UNLISTED_SEEN.store(0, Ordering::SeqCst);
}

/// Whether this process asked its node to stop (`EdetNodeHandle::shutdown`).
pub fn stopping() -> bool {
    STOPPING.load(Ordering::SeqCst)
}

/// Called when a node is stopped on purpose: its actors go down in no set
/// order, and the channel closing then is no failure.
pub fn stop_on_purpose() {
    STOPPING.store(true, Ordering::SeqCst);
}

/// A fresh process's state, and a safety failure as the watch records it,
/// for a test that drives `run` without an engine.
#[cfg(test)]
pub(crate) fn reset_for_test(failure: Option<&str>) {
    STOPPING.store(false, Ordering::SeqCst);
    *FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = failure.map(str::to_string);
    *DIVERGENCE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// A divergence as the watch raises it, for a test that drives `run` without
/// an engine.
#[cfg(test)]
pub(crate) fn diverge_for_test(height: u64) {
    raise_divergence(Divergence { height: Some(height), line: format!("{DIVERGED} (height={height})") });
}

struct Watch;

#[derive(Default)]
struct Fields {
    message: String,
    reason: String,
    height: String,
    peer: String,
    connection: String,
    /// Every field but the message, `name=value`, for the operator's log.
    rest: Vec<String>,
}

impl Fields {
    fn record(&mut self, field: &Field, value: String) {
        match field.name() {
            "message" => self.message = value,
            name => {
                if name == "reason" {
                    self.reason = value.clone();
                }
                if name == "height" {
                    self.height = value.clone();
                }
                if name == "peer" {
                    self.peer = value.clone();
                }
                if name == "connection_id" {
                    self.connection = value.clone();
                }
                self.rest.push(format!("{name}={value}"));
            }
        }
    }
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.record(field, value.to_owned());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.record(field, format!("{value:?}"));
    }
}

impl<S: Subscriber> Layer<S> for Watch {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let mut fields = Fields::default();
        event.record(&mut fields);
        if event.metadata().target().starts_with(NETWORK_TARGET) {
            if let Some(id) = named_peer(&fields.message) {
                peer_seen(id);
            } else if let Some(id) = closed_connection(&fields.message) {
                inbound_closed(id);
            }
            return;
        }
        if event.metadata().target().starts_with(DISCOVERY_TARGET) {
            if fields.message == REFUSED && !fields.peer.is_empty() {
                peer_refused(&fields.peer);
            } else if fields.message == ACCEPTED && !fields.connection.is_empty() {
                inbound_opened(&fields.connection);
            }
            return;
        }
        if fields.message == DIVERGED {
            let line = if fields.rest.is_empty() {
                fields.message.clone()
            } else {
                format!("{} ({})", fields.message, fields.rest.join(", "))
            };
            raise_divergence(Divergence { height: fields.height.parse().ok(), line });
            return;
        }
        if fields.message != SAFETY_FAILURE {
            return;
        }
        {
            let mut failure = FAILURE.lock().unwrap_or_else(|e| e.into_inner());
            if failure.is_some() {
                return;
            }
            *failure = Some(fields.reason.clone());
        }
        let advice = if fields.reason.contains(REPLAY_DIVERGED) {
            "Replaying the log re-derived a vote or a proposal other than the one it records, and signing that one \
             would be signing twice: a restart replays the same log and halts here again, so the log goes aside only \
             once the set is past this height (doc/runbook.md, section 4)."
        } else {
            "Do NOT restart it unattended: repair the disk, and restart once the log is sound (doc/runbook.md, \
             section 4)."
        };
        say!(
            "HALT: the consensus engine stopped on a safety failure of its own log ({}). This validator signs \
             nothing further and answers every read with 503. {advice}",
            fields.reason
        );
        if let Some(hook) = HOOK
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            hook(&fields.reason);
        }
    }
}

/// What the watch reads: the engine's and the consensus core's ERROR events,
/// the network layer's connection and identity lines (TRACE and INFO) and its
/// close line (DEBUG), and the discovery layer's refusal (WARN) and its
/// inbound line (DEBUG).
fn watched(meta: &tracing::Metadata<'_>) -> bool {
    let level = *meta.level();
    (level == Level::ERROR && (meta.target().starts_with(ENGINE_TARGET) || meta.target().starts_with(CONSENSUS_TARGET)))
        || (meta.target().starts_with(NETWORK_TARGET)
            && (level == Level::TRACE || level == Level::DEBUG || level == Level::INFO))
        || (meta.target().starts_with(DISCOVERY_TARGET) && (level == Level::WARN || level == Level::DEBUG))
}

/// The text layer's filter when `RUST_LOG` is unset (`install`).
pub const DEFAULT_LOG_FILTER: &str =
    "info,arc_malachitebft_core_consensus=warn,arc_malachitebft_engine::consensus=warn,arc_malachitebft_engine::network=warn";

/// Install the process's logging: plain text filtered by `RUST_LOG`, and the
/// watch behind its own filter.
///
/// **The default is `info` with the engine's per-height lines off**: the
/// consensus core (`arc_malachitebft_core_consensus`: every vote received,
/// every round started, every timeout scheduled, every vote cast, every
/// proposal, every decision) and the engine's `consensus` and `network`
/// targets (`Height finalized`, `Updating validator set`) at `warn`. At one
/// empty block a second those three write about 19 lines and 4.8 KB a
/// height, some 375 MB a day on a four-validator chain, 95% of the log and
/// none of it about this node; everything else stays at `info` (the engine's
/// node and sync lines, libp2p, this crate), and every `WARN` and `ERROR`
/// still prints. `RUST_LOG=info` restores the per-height lines (the
/// Byzantine harness, which reads `Decided …` off a node's log, sets it).
/// The watch below reads the engine's ERROR events through its own filter, so
/// no text filter reaches a halt.
///
/// `with_ansi(false)` is not cosmetic: a validator's output goes to a file or
/// journald, and colour codes land inside field names, so `height=1` is
/// written as `height<esc>=<esc>1` and anything reading the log (an
/// operator's grep, an alert rule, `tests/malachite_byzantine.rs`'s
/// conflicting-certificate parser) silently matches nothing.
pub fn install() -> Result<(), String> {
    let text = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG_FILTER)));
    let watch = Watch.with_filter(filter_fn(watched));
    tracing_subscriber::registry()
        .with(text)
        .with(watch)
        .try_init()
        .map_err(|e| e.to_string())?;
    INSTALLED.store(true, Ordering::SeqCst);
    Ok(())
}

/// Called by `EdetApp::start`: the watch is in this process. A process that
/// installed its own subscriber first cannot have it added, and is refused
/// rather than run a validator whose safety hang would read as a clean exit.
pub fn ensure_installed() -> eyre::Result<()> {
    if !INSTALLED.load(Ordering::SeqCst) {
        if let Err(e) = install() {
            if !INSTALLED.load(Ordering::SeqCst) {
                return Err(eyre::eyre!(
                    "refusing to run consensus: this process already has a tracing subscriber without the engine's \
                     safety watch ({e}), and without it a validator whose consensus log failed exits as if it had \
                     been stopped"
                ));
            }
        }
    }
    STOPPING.store(false, Ordering::SeqCst);
    // A divergence ended the previous engine in this process, if any; the
    // consensus log it left is sound and this start replays it.
    *DIVERGENCE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// The pinned engine's crates, located through `Cargo.lock` the way cargo
    /// checks a git dependency out: `$CARGO_HOME/git/checkouts/<name>-<hash>/<short rev>`.
    fn pinned_crates() -> PathBuf {
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let lock = std::fs::read_to_string(manifest.join("../../Cargo.lock")).expect("Cargo.lock");
        let rev = lock
            .split("[[package]]")
            .find(|p| p.contains("name = \"arc-malachitebft-engine\""))
            .and_then(|p| p.split('#').nth(1))
            .map(|r| r.trim_end_matches(|c: char| !c.is_ascii_hexdigit()).to_string())
            .expect("the engine is a git dependency with a pinned revision");
        let cargo_home = std::env::var_os("CARGO_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").expect("HOME")).join(".cargo"));
        let checkouts = cargo_home.join("git/checkouts");
        std::fs::read_dir(&checkouts)
            .unwrap_or_else(|e| panic!("{}: {e}", checkouts.display()))
            .filter_map(|d| d.ok())
            .filter(|d| d.file_name().to_string_lossy().starts_with("malachite-"))
            .map(|d| d.path().join(&rev[..7]).join("code/crates"))
            .find(|p| p.join("engine/src").is_dir())
            .unwrap_or_else(|| panic!("no checkout of malachite at {} under {}", &rev[..7], checkouts.display()))
    }

    fn pinned_engine_src() -> PathBuf {
        pinned_crates().join("engine/src")
    }

    /// Source text with every whitespace character removed, so a check reads
    /// a call and not its formatting.
    fn squeezed(text: &str) -> String {
        text.chars().filter(|c| !c.is_whitespace()).collect()
    }

    /// The gate on what this module keys on: the supervisor raises the line,
    /// at ERROR, with the reason as a field; the WAL paths route there; and
    /// the supervisor stops its children, which is the channel close `run`
    /// reads.
    #[test]
    fn the_safety_failure_line_is_one_upstream_raises() {
        let src = pinned_engine_src();
        let read = |rel: &str| std::fs::read_to_string(src.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
        let node = read("node.rs");
        assert!(
            node.contains(&format!("error!(reason = %reason, \"{SAFETY_FAILURE}\")")),
            "the node supervisor no longer raises `{SAFETY_FAILURE}` at ERROR with a `reason` field"
        );
        assert!(node.contains("stop_children"), "the supervisor no longer stops its children on a safety failure");
        let failure = read("util/failure.rs");
        assert!(
            failure.contains("NodeMsg::SafetyFailure(reason)") && failure.contains("pending::<()>().await"),
            "`hang_on_safety_failure` no longer casts the safety failure and hangs"
        );
        assert!(
            read("wal/thread.rs").contains("NodeMsg::SafetyFailure("),
            "a panicked WAL thread no longer reports a safety failure"
        );
        let consensus = read("consensus.rs");
        for path in ["self.wal_flush(state.phase, state.is_validator)", "Corrupted WAL entry encountered"] {
            assert!(consensus.contains(path), "the consensus actor no longer reaches the safety hang at `{path}`");
        }

        // **A replay that diverges is that hang too.** The core returns
        // `ReplayDivergence` where a re-derived vote or proposal is not the
        // one the log records, its text ends in `REPLAY_DIVERGED`, and the
        // replay loop hands any entry it cannot apply to the hang, never to a
        // retry or a fresh signature.
        let core = pinned_crates().join("core-consensus/src");
        let core_read = |rel: &str| std::fs::read_to_string(core.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
        let error = core_read("error.rs");
        assert!(
            error.contains(&format!("{REPLAY_DIVERGED}\")]"))
                && error.contains("ReplayDivergence(RecordKind, Ctx::Height, Round)"),
            "the replay divergence error no longer reads `... {REPLAY_DIVERGED}`"
        );
        assert!(
            core_read("handle/signature.rs")
                .matches("return Err(Error::ReplayDivergence(")
                .count()
                >= 2,
            "a re-derived vote or proposal that disagrees with the log is no longer refused"
        );
        assert!(
            squeezed(&consensus).contains(&squeezed(
                "if let Err(e) = self.process_input(myself, state, entry).await { error!(\"Error when replaying entry: \
                 {e}\");"
            )) && squeezed(&consensus).contains(&squeezed(
                "hang_on_safety_failure(&self.node, async { Err::<(), _>(e) }, |e| { format!(\"WAL replay entry \
                 cannot be applied: {e}\") })"
            )),
            "a replayed entry that cannot be applied no longer reaches the safety hang"
        );
    }

    /// The gate on the second trigger. The consensus core raises the line at
    /// ERROR, under the target the watch reads, with the origin's `Debug`
    /// appended and the height as a field, and RETURNS: no decision, no
    /// panic, consensus blocked until a restart. A locally invalid synced
    /// verdict is forwarded with origin `Sync`, so that is the line this node
    /// gave in this process; the certificate path names `Consensus` whatever
    /// the stored verdict's origin, which is what a restart replaying an old
    /// verdict logs, and an `Invalid` stored value is upgraded by a later
    /// `Valid`, which is how that restart recovers. If any of these moves, the
    /// halt keys on a line upstream no longer means, or halts a node that would
    /// have rejoined.
    #[test]
    fn the_divergence_line_is_one_upstream_raises() {
        let crates = pinned_crates();
        let read = |rel: &str| std::fs::read_to_string(crates.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));

        let manifest = read("core-consensus/Cargo.toml");
        assert!(
            manifest.contains("name = \"arc-malachitebft-core-consensus\"") && !manifest.contains("[lib]"),
            "the consensus core's events no longer carry the target `{CONSENSUS_TARGET}`"
        );
        let sync = read("core-consensus/src/handle/sync.rs");
        let raised = format!("\"{INVALID_CERTIFIED} {{origin:?}}\"");
        let at = sync
            .find(&raised)
            .unwrap_or_else(|| panic!("`maybe_sync_decision` no longer raises {raised}"));
        let before = &sync[..at];
        let call = &before[before.rfind("error!(").expect("the line is an `error!`")..];
        assert!(call.contains("%height"), "the line no longer carries the height as a field");
        let after = squeezed(&sync[at..]);
        assert!(after.starts_with(&squeezed(&format!("{raised});return Ok(());"))), "the line no longer returns");
        assert!(
            squeezed(&sync)
                .contains("maybe_sync_decision(co,state,metrics,proposed_value.clone(),ValueOrigin::Consensus,)"),
            "the certificate path no longer names `Consensus` for a stored verdict"
        );

        let origin = read("core-types/src/value.rs");
        let decl = origin.find("pub enum ValueOrigin {").expect("`ValueOrigin`");
        assert!(origin[..decl]
            .trim_end()
            .ends_with("#[derive(Copy, Clone, Debug, PartialEq, Eq)]"));
        assert!(origin[decl..].contains("Sync,"), "`ValueOrigin::Sync` is gone");
        assert_eq!(DIVERGED, format!("{INVALID_CERTIFIED} Sync"));

        let engine = squeezed(&read("engine/src/consensus.rs"));
        assert!(
            engine.contains("Msg::<Ctx>::ReceivedProposedValue(proposed,ValueOrigin::Sync,)"),
            "a synced verdict is no longer forwarded with origin `Sync`"
        );
        let keeper = squeezed(&read("core-consensus/src/full_proposal.rs"));
        assert!(
            keeper.contains("(Invalid,Valid)=>{") && keeper.contains("*stored_validity=new_validity;"),
            "a stored `Invalid` is no longer upgraded by a later `Valid`, so a restart would not recover"
        );
    }

    /// The watch on the second trigger: the core's line with origin `Sync`
    /// halts and names the height; with origin `Consensus` nothing happens;
    /// the same text from another crate's target is not read.
    ///
    /// Mutation that bites: drop `CONSENSUS_TARGET` from `watched`, or key on
    /// `INVALID_CERTIFIED` alone — the first misses the line, the second halts
    /// on the restart's replayed verdict.
    #[test]
    fn the_watch_halts_on_a_synced_block_this_node_refused_and_only_then() {
        use tracing_subscriber::layer::SubscriberExt;

        #[derive(Debug)]
        #[allow(dead_code)]
        enum ValueOrigin {
            Sync,
            Consensus,
        }
        let calls = std::sync::Arc::new(Mutex::new(Vec::<Divergence>::new()));
        let seen = calls.clone();
        on_divergence(Box::new(move |d| seen.lock().unwrap().push(d.clone())));
        reset_for_test(None);

        let subscriber = tracing_subscriber::registry().with(Watch.with_filter(filter_fn(watched)));
        tracing::subscriber::with_default(subscriber, || {
            let (height, round) = (7u64, 0u32);
            let origin = ValueOrigin::Consensus;
            tracing::error!(target: "arc_malachitebft_core_consensus::handle::sync", %height, %round,
                "Commit certificate for invalid value from {origin:?}");
            assert_eq!(divergence(), None, "a replayed verdict, which the synced one may still upgrade");
            let origin = ValueOrigin::Sync;
            tracing::error!(target: "some_other_crate", %height, %round,
                "Commit certificate for invalid value from {origin:?}");
            assert_eq!(divergence(), None, "another crate's text is not upstream's line");
            tracing::error!(target: "arc_malachitebft_core_consensus::handle::sync", %height, %round,
                "Commit certificate for invalid value from {origin:?}");
        });
        let d = divergence().expect("a synced block this node refused halts it");
        assert_eq!(d.height, Some(7));
        assert!(d.line.starts_with(DIVERGED) && d.line.contains("height=7"), "{}", d.line);
        assert_eq!(calls.lock().unwrap().as_slice(), [d], "the hook halts the replica once");
        reset_for_test(None);
    }

    /// The gate on what the peer watch keys on: the network layer raises its
    /// connection line at TRACE and its identity line at INFO, each with the
    /// peer id where `named_peer` reads it, under the target the watch reads.
    #[test]
    fn the_connection_and_identity_lines_are_ones_upstream_raises() {
        let crates = pinned_crates();
        let read = |rel: &str| std::fs::read_to_string(crates.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
        let manifest = read("network/Cargo.toml");
        assert!(
            manifest.contains("name = \"arc-malachitebft-network\"") && !manifest.contains("[lib]"),
            "the network layer's events no longer carry the target `{NETWORK_TARGET}`"
        );
        let lib = squeezed(&read("network/src/lib.rs"));
        assert!(
            lib.contains(&squeezed(&format!(
                "trace!(\"{CONNECTED}{{peer_id}} with connection id {{connection_id}}\");"
            ))),
            "the connection line moved"
        );
        assert!(
            lib.contains(&squeezed(&format!("info!(\"{IDENTIFIED}{{peer_id}}: protocol={{:?}} agent={{:?}}\","))),
            "the identity line moved"
        );

        let manifest = read("discovery/Cargo.toml");
        assert!(
            manifest.contains("name = \"arc-malachitebft-discovery\"") && !manifest.contains("[lib]"),
            "the discovery layer's events no longer carry the target `{DISCOVERY_TARGET}`"
        );
        let identify = squeezed(&read("discovery/src/handlers/identify.rs"));
        assert!(
            identify.contains(&squeezed(&format!(
                "if !self.allows_peer_under_policy(&peer_id) {{ warn!( peer = %peer_id, %connection_id, \"{REFUSED}\" );"
            ))),
            "the gate's refusal line moved, or no longer names the peer in a `peer` field"
        );
    }

    /// **The gate admits every configured peer id, in either form an entry
    /// takes, across every disconnect; it drops every message anyone else
    /// sends, and refuses everyone else's connection at the identity exchange
    /// and not before.** Read off the pin, since the gate is upstream's:
    ///
    /// * `is_persistent_peer` asks, beside the slot a disconnect clears, the
    ///   `/p2p/` of every configured address, found wherever it sits in the
    ///   address, so an entry this node dials (`/ip4/A/tcp/P/p2p/ID`) and one
    ///   naming a peer that dials it (`/p2p/ID`, `engine_node::admitted_peers`)
    ///   both keep their peer admitted;
    /// * an entry of the id alone is never dialed, so naming a dialer keeps
    ///   the pair on one connection;
    /// * the refusal is asked where a peer's identity arrives, so a peer that
    ///   withholds its identity keeps its connection, which is why the
    ///   firewall stays the boundary;
    /// * a sync request asks the gate first (`admits_messages_from`, which is
    ///   the same policy), so a peer the config does not name is answered
    ///   nothing, identified or not;
    /// * the config's switch reaches both the network and the discovery layer.
    ///
    /// If any of these moves, `persistent_peers_only` refuses a validator
    /// after its first disconnect (an earlier pin's `handlers/close.rs` forgot
    /// a configured id and only an address re-learnt it), dials a peer twice,
    /// closes what the paper and the runbook say it leaves open, or serves a
    /// peer the config does not name.
    #[test]
    fn the_peer_gate_admits_every_configured_id_and_refuses_at_its_identity() {
        let crates = pinned_crates();
        let read = |rel: &str| std::fs::read_to_string(crates.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));

        let lib = squeezed(&read("discovery/src/lib.rs"));
        assert!(
            lib.contains(&squeezed(
                "fn is_pinned_persistent_peer(&self, peer_id: &PeerId) -> bool { self.bootstrap_nodes.iter().any(|(_, \
                 addrs)| { addrs .iter() .any(|addr| util::peer_id_from_multiaddr(addr) == Some(*peer_id)) }) }"
            )),
            "the gate no longer reads the /p2p/ of every configured address"
        );
        assert!(
            lib.contains(&squeezed(
                ".any(|(maybe_peer_id, _)| maybe_peer_id == &Some(*peer_id)) || self.is_pinned_persistent_peer(peer_id)"
            )),
            "a configured id is no longer persistent once a disconnect cleared its slot"
        );
        assert!(
            lib.contains(&squeezed(
                "fn allows_peer_under_policy(&self, peer_id: &PeerId) -> bool { !self.config.persistent_peers_only || \
                 self.is_persistent_peer(peer_id) }"
            )),
            "the gate no longer admits exactly the persistent peers"
        );
        let util = squeezed(&read("discovery/src/util.rs"));
        assert!(
            util.contains(&squeezed(
                "pub fn peer_id_from_multiaddr(addr: &Multiaddr) -> Option<PeerId> { addr.iter().find_map(|protocol| { \
                 if let libp2p::multiaddr::Protocol::P2p(peer_id) = protocol { Some(peer_id) } else { None } }) }"
            )),
            "an entry's peer id is no longer read wherever its /p2p/ sits"
        );
        assert!(
            util.contains(&squeezed(
                "pub fn is_peer_id_only(addr: &Multiaddr) -> bool { strip_peer_id_from_multiaddr(addr).is_empty() }"
            )),
            "an entry of the id alone is no longer recognised as one"
        );
        assert!(
            squeezed(&read("discovery/src/handlers/dial.rs"))
                .contains(&squeezed("if listen_addrs.iter().all(crate::util::is_peer_id_only) { continue; }")),
            "an entry of the id alone is dialed, and a pair named from both ends keeps two connections"
        );

        let network = read("network/src/lib.rs");
        let identified = network.find(IDENTIFIED).expect("the identity line");
        let after = squeezed(&network[identified..]);
        let asks = after
            .find("state.discovery.handle_new_peer(")
            .expect("the identity handler asks the gate");
        assert!(
            asks < after.find("Event::PeerConnected").unwrap_or(usize::MAX),
            "the gate is no longer asked where a peer's identity arrives"
        );
        assert!(
            squeezed(&network).contains(&squeezed(
                "fn admits_messages_from(state: &State, peer: &libp2p::PeerId) -> bool { \
                 state.discovery.allows_peer_under_policy(peer) }"
            )),
            "what a peer sends is no longer judged by the gate's own policy"
        );
        let sync = &network[network.find("async fn handle_sync_event(").expect("the sync handler")..];
        let sync = squeezed(&sync[..sync.find("\n}\n").expect("its end")]);
        let asked = sync
            .find(&squeezed("if !admits_messages_from(state, &peer) {"))
            .expect("a sync message no longer asks the gate: a peer the config does not name may be served");
        let kept = sync
            .find("state.sync_channels.insert(request_id,channel);")
            .expect("the request is kept");
        assert!(asked < kept, "a sync request is kept before the gate is asked");

        let spawn = read("app/src/spawn.rs");
        assert_eq!(
            spawn.matches("persistent_peers_only: cfg.p2p.persistent_peers_only,").count(),
            2,
            "the config's switch no longer reaches both the network and the discovery layer"
        );
    }

    /// **A peer neither listed nor configured is named and counted**, once,
    /// whether it is heard connecting or identifying; a listed one is not, the
    /// same text from another crate is not read, and nothing is called
    /// unlisted before the list is set. A peer that only listened left no
    /// line in this node's log.
    ///
    /// Mutation that bites: drop the network arm from `watched`; nothing is
    /// counted.
    #[test]
    fn a_peer_neither_listed_nor_configured_is_named_and_counted() {
        use tracing_subscriber::layer::SubscriberExt;

        reset_unlisted_for_test();
        let (validator, stranger, listener) = ("12D3KooWValidator", "12D3KooWStranger", "12D3KooWListener");
        let subscriber = tracing_subscriber::registry().with(Watch.with_filter(filter_fn(watched)));
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(target: "arc_malachitebft_network", "Received identity from {stranger}: protocol=\"x\"");
            assert_eq!(unlisted_peers(), 0, "nothing is unlisted before the list is set");
            listed([validator.to_string()]);
            tracing::info!(target: "arc_malachitebft_network", "Received identity from {validator}: protocol=\"x\"");
            assert_eq!(unlisted_peers(), 0, "a listed peer is not counted");
            tracing::info!(target: "arc_malachitebft_network", "Received identity from {stranger}: protocol=\"x\"");
            tracing::info!(target: "arc_malachitebft_network", "Received identity from {stranger}: protocol=\"x\"");
            assert_eq!(unlisted_peers(), 1, "an unlisted one is, once");
            tracing::trace!(target: "arc_malachitebft_network", "Connected to {listener} with connection id 3");
            assert_eq!(unlisted_peers(), 2, "and one heard only connecting");
            tracing::info!(target: "some_other_crate", "Received identity from 12D3KooWElsewhere: protocol=\"x\"");
            assert_eq!(unlisted_peers(), 2, "another crate's text is not upstream's line");
        });
        reset_unlisted_for_test();
    }

    /// **A validator the ledger names and no entry configures is named when
    /// the gate refuses it**, once: the gate admits what `config.toml` named
    /// at boot, so a validator seated since is refused until this node runs
    /// `add-peer` and restarts, and the line says which. A stranger's refusal
    /// adds nothing to what reaching the port already said, and another
    /// crate's text is not the gate's.
    ///
    /// Mutation that bites: drop the discovery arm from `watched`; nothing is
    /// named.
    #[test]
    fn a_validator_the_ledger_names_and_no_entry_configures_is_named_when_refused() {
        use tracing_subscriber::layer::SubscriberExt;

        reset_unlisted_for_test();
        let (seated, stranger) = ("12D3KooWSeated", "12D3KooWStranger");
        let subscriber = tracing_subscriber::registry().with(Watch.with_filter(filter_fn(watched)));
        tracing::subscriber::with_default(subscriber, || {
            listed([seated.to_string()]);
            for _ in 0..3 {
                tracing::warn!(target: "arc_malachitebft_discovery::handlers::identify", peer = %seated,
                    connection_id = 4, "Rejecting connection from non-persistent peer as persistent_peers_only mode is on");
            }
            tracing::warn!(target: "arc_malachitebft_discovery::handlers::identify", peer = %stranger,
                connection_id = 5, "Rejecting connection from non-persistent peer as persistent_peers_only mode is on");
            tracing::warn!(target: "some_other_crate", peer = %"12D3KooWElsewhere",
                "Rejecting connection from non-persistent peer as persistent_peers_only mode is on");
        });
        assert_eq!(refused_validators(), vec![seated.to_string()], "the seated validator, once, and nobody else");
        assert_eq!(unlisted_peers(), 0, "a refusal is not a peer reaching the port a second time");
        reset_unlisted_for_test();
    }

    /// **A replay that diverges halts the node on its consensus log**: the
    /// supervisor's line with the replay's reason is the safety hang, the
    /// replica halts through the hook and the reason is kept, so `run` hangs
    /// rather than handing a supervisor a restart that diverges again.
    #[test]
    fn a_replay_that_diverges_is_a_safety_failure_of_the_consensus_log() {
        use tracing_subscriber::layer::SubscriberExt;

        let calls = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = calls.clone();
        on_safety_failure(Box::new(move |reason| seen.lock().unwrap().push(reason.to_string())));
        reset_for_test(None);
        let reason = format!(
            "WAL replay entry cannot be applied: Write-ahead log replay re-derived a prevote at height 9, round 0 \
             {REPLAY_DIVERGED}"
        );
        let subscriber = tracing_subscriber::registry().with(Watch.with_filter(filter_fn(watched)));
        tracing::subscriber::with_default(subscriber, || {
            tracing::error!(target: "arc_malachitebft_engine::node", reason = %reason, "Safety-critical failure detected");
        });
        assert_eq!(safety_failure().as_deref(), Some(reason.as_str()));
        assert_eq!(calls.lock().unwrap().as_slice(), [reason], "the hook halts the replica once");
        reset_for_test(None);
    }
    /// **Established inbound connections beyond the set are said so after
    /// thirty seconds, once per stretch.** The set is the four the list
    /// names; a fifth connection, held, is reported when it has stood for
    /// `INBOUND_OVER` and not before, once, and a close that brings the count
    /// back to the set ends the stretch so the next is reported afresh. An
    /// outbound connection, another crate's line and a close of a connection
    /// nobody counted change nothing.
    ///
    /// Mutation that bites: drop the DEBUG arm of the discovery target from
    /// `watched`; no connection is ever counted and the fifth is never named.
    #[test]
    fn inbound_connections_beyond_the_set_are_named_after_thirty_seconds_once() {
        use tracing_subscriber::layer::SubscriberExt;

        reset_unlisted_for_test();
        let t0 = Instant::now();
        let at = |secs: u64| t0 + Duration::from_secs(secs);
        let subscriber = tracing_subscriber::registry().with(Watch.with_filter(filter_fn(watched)));
        tracing::subscriber::with_default(subscriber, || {
            let accept = |id: u32| {
                tracing::debug!(target: "arc_malachitebft_discovery::handlers::dial", peer = %"12D3KooWPeer",
                    connection_id = %id, "Accepted incoming connection from peer (inbound)");
            };
            let close = |id: u32| {
                tracing::debug!(target: "arc_malachitebft_network",
                    "SwarmEvent::ConnectionClosed: peer_id=12D3KooWPeer, connection_id={id}, num_established=0");
            };
            assert_eq!(inbound_over(at(0)), None, "nothing is over before the list is set");
            listed(["a", "b", "c", "d"].map(String::from));
            for id in 1..=4 {
                accept(id);
            }
            tracing::debug!(target: "arc_malachitebft_discovery::handlers::dial", peer = %"12D3KooWPeer",
                connection_id = 90, "Connected to peer (outbound)");
            tracing::debug!(target: "some_other_crate", peer = %"12D3KooWPeer", connection_id = 91,
                "Accepted incoming connection from peer (inbound)");
            assert_eq!(inbound_over(at(0)), None, "as many as the set holds is the set");
            assert_eq!(inbound_over(at(600)), None, "and stays so, however long");

            accept(5);
            assert_eq!(inbound_over(at(1000)), None, "the stretch starts when it is first seen");
            assert_eq!(inbound_over(at(1029)), None, "twenty-nine seconds in");
            assert_eq!(inbound_over(at(1031)), Some((5, 4)), "thirty seconds in, named");
            assert_eq!(inbound_over(at(1090)), None, "once");

            close(99);
            assert_eq!(inbound_over(at(1100)), None, "a close nobody counted changes nothing, and it is still said");
            close(5);
            assert_eq!(inbound_over(at(1200)), None, "back at the set ends the stretch");
            accept(6);
            assert_eq!(inbound_over(at(1210)), None, "a new stretch starts again");
            assert_eq!(inbound_over(at(1241)), Some((5, 4)), "and is named in its turn");
        });
        reset_unlisted_for_test();
    }

    /// **The count is looked at on a timer, not at a commit**: a validator
    /// whose places are full commits nothing, so a look made at a commit
    /// never comes when it is wanted. Here no commit happens at all, and the
    /// task still reports once the stretch is thirty seconds old.
    ///
    /// Mutation that bites: look only when something else calls
    /// `inbound_over` at a commit; the channel stays empty.
    #[tokio::test]
    async fn the_inbound_count_is_looked_at_without_a_commit() {
        use tracing_subscriber::layer::SubscriberExt;

        reset_unlisted_for_test();
        let subscriber = tracing_subscriber::registry().with(Watch.with_filter(filter_fn(watched)));
        let _guard = tracing::subscriber::set_default(subscriber);
        listed(["a", "b", "c", "d"].map(String::from));
        for id in 1..=5 {
            tracing::debug!(target: "arc_malachitebft_discovery::handlers::dial", peer = %"12D3KooWPeer",
                connection_id = %id, "Accepted incoming connection from peer (inbound)");
        }
        let t0 = Instant::now();
        let mut looks = 0u64;
        let (said, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(look_at_inbound(
            Duration::from_millis(5),
            move || {
                looks += 1;
                t0 + Duration::from_secs(16 * looks)
            },
            move |over| {
                if over.is_some() {
                    let _ = said.send(over);
                }
            },
        ));
        let first = tokio::time::timeout(Duration::from_secs(5), heard.recv()).await;
        task.abort();
        assert_eq!(first.ok().flatten(), Some(Some((5, 4))), "named by the timer, with no commit");
        reset_unlisted_for_test();
    }

    /// **The lines the inbound count reads are ones upstream raises**, where
    /// the watch reads them: the discovery layer's acceptance of an inbound
    /// connection with its id as a `connection_id` field, and the network
    /// layer's close with the id after `connection_id=`.
    #[test]
    fn the_inbound_lines_are_ones_upstream_raises() {
        let crates = pinned_crates();
        let read = |rel: &str| std::fs::read_to_string(crates.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
        assert!(
            squeezed(&read("discovery/src/handlers/dial.rs")).contains(&squeezed(&format!(
                "debug!( peer = %peer_id, %connection_id, remote_address = %remote_addr, \"{ACCEPTED}\" );"
            ))),
            "the discovery layer no longer logs an inbound connection as `{ACCEPTED}` with a connection_id field"
        );
        assert!(
            squeezed(&read("network/src/lib.rs")).contains(&squeezed(&format!(
                "debug!( \"{CLOSED}peer_id={{}}, connection_id={{}}, num_established={{}}\","
            ))),
            "the network layer no longer logs a close as `{CLOSED}peer_id=.., connection_id=..`"
        );
        assert_eq!(
            closed_connection("SwarmEvent::ConnectionClosed: peer_id=X, connection_id=17, num_established=0"),
            Some("17")
        );
        assert_eq!(closed_connection("Connection closed with X, reason: unknown"), None);
    }

    /// **The pinned upstream offers the application no close for a connection
    /// that has not identified**, which is why a peer that completes the
    /// handshake and says nothing is a place held that the node can only
    /// count (`watch_inbound`). Read off the pin:
    ///
    /// * the control messages the engine sends the swarm are a fixed list, and
    ///   none closes a connection; the engine's own network actor takes the
    ///   same list;
    /// * the swarm closes a connection in three places, a verdict on a
    ///   validator proof it was SENT, a protocol the peer IDENTIFIED with, and
    ///   the discovery layer's queue of peers it has identified.
    ///
    /// If this goes red after a repin, read what the new message or call
    /// closes: a close before identify is the remedy `doc/runbook.md`
    /// (section 1) says upstream does not offer.
    #[test]
    fn the_pin_offers_no_close_for_a_connection_that_has_not_identified() {
        let crates = pinned_crates();
        let read = |rel: &str| std::fs::read_to_string(crates.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
        let variants = |text: &str, head: &str| -> Vec<String> {
            let body = &text[text.find(head).unwrap_or_else(|| panic!("`{head}` is gone")) + head.len()..];
            let body = &body[..body.find("\n}\n").expect("the enum's end")];
            body.lines()
                .filter(|l| l.starts_with("    ") && !l.starts_with("     ") && !l.trim_start().starts_with("//"))
                .filter_map(|l| l.trim().split(['(', ' ', '{', ',']).next().map(str::to_string))
                .filter(|v| v.chars().next().is_some_and(char::is_uppercase))
                .collect()
        };
        let network = read("network/src/lib.rs");
        assert_eq!(
            variants(&network, "pub enum CtrlMsg {"),
            [
                "Publish",
                "Broadcast",
                "SyncRequest",
                "SyncReply",
                "SyncCancelReply",
                "UpdateValidatorSet",
                "ValidatorProofVerified",
                "DumpState",
                "UpdatePersistentPeers",
                "Shutdown"
            ],
            "the swarm takes a control message it did not: does it close a connection?"
        );
        assert_eq!(
            variants(&read("engine/src/network.rs"), "pub enum Msg<Ctx: Context> {"),
            [
                "Subscribe",
                "PublishConsensusMsg",
                "PublishLivenessMsg",
                "PublishProposalPart",
                "BroadcastStatus",
                "OutgoingRequest",
                "CancelRequest",
                "OutgoingResponse",
                "CancelInboundRequest",
                "DumpState",
                "UpdatePersistentPeers",
                "UpdateValidatorSet",
                "ValidatorProofVerified",
                "NewEvent"
            ],
            "the engine's network actor takes a message it did not: does it close a connection?"
        );
        assert_eq!(
            network.matches("swarm.disconnect_peer_id(").count(),
            2,
            "the swarm closes a connection somewhere it did not"
        );
        assert_eq!(
            squeezed(&network)
                .matches("state.discovery.close_connection(&mutswarm,peer_id,connection_id)")
                .count(),
            1,
            "the swarm closes a connection from the discovery queue somewhere it did not"
        );
        let invalid = squeezed(&network[network.find("CtrlMsg::ValidatorProofVerified {").expect("the verdict")..]);
        assert!(
            invalid
                .find("if!result.is_valid()")
                .is_some_and(|at| at < invalid.find("disconnect_peer_id").unwrap_or(0)),
            "a close on a validator proof is no longer on an invalid verdict"
        );
        let identified = network.find(IDENTIFIED).expect("the identity line");
        assert!(
            network[identified..].contains("Incompatible protocol version, disconnecting peer"),
            "the protocol close is no longer after the identity"
        );
        assert!(
            squeezed(&read("app/src/spawn.rs")).contains("idle_connection_timeout:Duration::from_secs(15*60),"),
            "the transport's idle timeout is no longer fifteen minutes, and the runbook says it is"
        );
    }
}
