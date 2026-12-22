//! The node's client surface: an HTTP API over the replica the consensus
//! engine drives, plus the shared `Node`/`NodeCore` handle the Tauri app
//! reads in-process. Enabled by the `serve` feature, which the `malachite`
//! feature implies — the engine builds its client API out of this module.
//!
//! It contains no consensus. A dev-only networked consensus for
//! the local multi-node harness lived here, and `just dev`, the desktop
//! client and most of this crate's tests all ran on it rather than on the
//! engine we deploy. Two rules that held only on that driver reached a
//! release before it was removed.

pub(crate) mod auth;
mod core;
mod driver;
mod http;
mod listener;
pub mod p2p;
pub mod pending;
mod ratelimit;
pub use ratelimit::Table;
pub mod refusal;
pub(crate) mod replay;
pub mod sealed;
#[cfg(test)]
mod tests;
pub mod views;

pub use auth::{
    body_digest, viewer_auth_message, viewer_auth_message_for, Viewer, ViewerAuthError, ViewerParty,
    TIMESTAMP_SKEW_SECS, VIEWER_DOMAIN,
};
pub(crate) use auth::{VIEWER_KEY_HEADER, VIEWER_NONCE_HEADER, VIEWER_SIG_HEADER, VIEWER_TS_HEADER};
pub use core::{
    CorridorGauge, Gauges, NodeCore, COARSE_SOURCE_FACTOR, DEFAULT_IPV6_SOURCE_PREFIX, MAX_IPV6_COARSE_FACTOR,
    MIN_IPV6_COARSE_FACTOR, MIN_IPV6_SOURCE_PREFIX, OUTCOME_CAP,
};
pub use driver::{pending_decline, pending_sign, submit, submit_answer, Node, NodeGuard};
pub use http::{client_router, Read};
pub use listener::{ListenerLimits, MAX_CONNECTIONS_CEILING, MAX_TIMEOUT_SECS};
pub use p2p::{
    p2p_digest, Refusal as P2pRefusal, P2P_DOMAIN, P2P_KEY_HEADER, P2P_NONCE_HEADER, P2P_REFUSED_HEADER,
    P2P_SIG_HEADER, P2P_TO_HEADER, P2P_TS_HEADER,
};
pub use pending::{PendingDeclineReq, PendingSignReq};

/// Configuration for one node's client surface.
#[derive(Clone, Debug)]
pub struct Config {
    /// The member this node validates for (its `EdetAddress`), for display.
    pub index: usize,
    pub listen_port: u16,
    /// Every validator's client base URL, in any order. TRANSACTION-gossip
    /// targets, not consensus peers — see `driver`. An entry naming this
    /// node's own listener is skipped (`driver::gossip_targets`).
    pub peers: Vec<String>,
    /// Accept transactions without checking their Ed25519 signatures.
    /// Harness escape hatch for shell-scripted smoke tests only — every
    /// real path (UI, tests) signs and leaves this off.
    pub allow_unsigned: bool,
    /// Directory for the durable WAL + snapshots. `None` keeps the
    /// replica in-memory only — a restart then loses the whole ledger, which
    /// is why every real launcher (the `serve` binary, the Tauri app) sets
    /// this; only ad-hoc/test configs leave it unset.
    pub data_dir: Option<String>,
    /// Write a state snapshot every this many committed blocks (0 = never;
    /// the WAL alone still replays deterministically, just from further
    /// back). Ignored when `data_dir` is `None`.
    pub snapshot_interval: u64,
    /// **How far back the WAL is kept**, in blocks — and therefore how long
    /// this validator may be down and still rejoin from a peer rather than
    /// from an operator carrying a snapshot. `crate::replica::
    /// DEFAULT_PRUNE_MARGIN_BLOCKS` is a day at the pace an empty block is
    /// held to and less on a busy chain, whose blocks with transactions are
    /// not held; `--prune-margin-blocks` moves it, and it is floored at two
    /// snapshot intervals whatever it says.
    pub prune_margin_blocks: u64,
    /// Bind the HTTP listener on every interface (`0.0.0.0`) instead of
    /// loopback-only. Default `false`: the whole client surface is plain HTTP,
    /// so the default keeps it reachable only from this host's own processes
    /// (a proxy in front of it, and on a same-host cluster its sibling node
    /// processes). Set for a multi-machine deployment whose validators reach
    /// each other's client ports directly; the CLI prints a warning when it is
    /// on. The gossip routes (`/p2p/*`) admit a post only under a validator's
    /// consensus-key signature (`p2p::admit`), however the listener is bound.
    pub bind_all: bool,
    /// Extra localhost UI dev-server ports (beyond the hardcoded default,
    /// 5173) to allow over CORS. The multi-instance `just dev N` harness
    /// runs one Vite dev server per node on `5173+i`, each a distinct
    /// origin that must reach only its own node's HTTP API.
    pub cors_ports: Vec<u16>,
    /// Trust `X-Forwarded-For` for the per-IP read budget, because this node
    /// sits behind a reverse proxy that sets it.
    ///
    /// **Default `false`, and the default is the safe one.** A header any
    /// client can set is a fresh rate-limit bucket per request when it is
    /// trusted and nothing rewrites it — which turns the read budget off. The
    /// cost of leaving it off behind a proxy is the mirror image and much
    /// smaller: every reader shares the proxy's one bucket, so the community
    /// throttles itself rather than the node being defenceless.
    ///
    /// **This is an operator's assertion about their own deployment**, and it
    /// is only sound when the proxy OVERWRITES the header rather than
    /// appending to it, and nothing but the proxy can reach the node's port.
    /// Both are properties of the deployment that no code here can check,
    /// which is why it is a flag and not a heuristic.
    ///
    /// Transport security is the same kind of statement. The client API is
    /// plain HTTP, and every authenticated read carries its own signature, so
    /// a credential read off the wire is already SPENT — each verified one is
    /// admitted once inside its window (`replay.rs`) — and its answer travels
    /// sealed to the key that signed it, as a wallet's submission travels
    /// sealed to the consensus key that signs this node's answers
    /// (`sealed.rs`). What stays in the clear is an anonymous read and the
    /// credential headers, which name who asks for what; a proxy terminating
    /// TLS in front of the node hides those, and is the operator's option —
    /// see `README.md`, which carries a reference configuration.
    pub trust_forwarded_for: bool,
    /// **The IPv6 prefix one per-source budget covers** (`core::source_key`):
    /// every address inside one prefix of this length spends one bucket of the
    /// read and gossip budgets, and every prefix inside one /48 spends the
    /// /48's bucket beside it (`ipv6_coarse_factor` times as large). An IPv4
    /// address is its own source, and an IPv4-mapped IPv6 address is the IPv4
    /// address it maps.
    ///
    /// `core::DEFAULT_IPV6_SOURCE_PREFIX` (64) unless the operator says
    /// otherwise (`--ipv6-source-prefix`), and never finer: a subscriber is
    /// assigned a /64 at the least, so a finer key hands one host as many
    /// fresh buckets as it has addresses. An operator whose readers' provider
    /// hands out /56s or /48s, and who sees a budget dodged across one, keys
    /// coarser, down to `core::MIN_IPV6_SOURCE_PREFIX` (48), at the price of
    /// every neighbour in that prefix sharing one bucket. A value outside the
    /// range is refused at the command line and clamped into it here.
    pub ipv6_source_prefix: u8,
    /// **How many sources' worth the /48 holding an IPv6 source may read**
    /// (`NodeCore::with_ipv6_coarse_factor`): its read and gossip buckets are
    /// this many times one source's, and every source inside it spends them
    /// beside its own.
    ///
    /// `core::COARSE_SOURCE_FACTOR` (32) unless the operator says otherwise
    /// (`--ipv6-coarse-factor`), from `core::MIN_IPV6_COARSE_FACTOR` (2) to
    /// `core::MAX_IPV6_COARSE_FACTOR` (256): higher where many readers sit in
    /// one provider's /48, lower where a /48 is seen reading past what it
    /// should. A value outside the range is refused at the command line and
    /// clamped into it here.
    pub ipv6_coarse_factor: u16,
    /// **How many dry runs and cold capacity pages this node computes at
    /// once** (`--dry-run-permits`; `Node::heavy_permit`): each is a pass over
    /// the whole ledger (a copy for a dry run, a max-flow per cut for a page),
    /// and the per-viewer bucket bounds one party's rate, not what many
    /// parties ask in the same second. `default_dry_run_permits()` (half the
    /// cores, at least one) unless the operator says otherwise; zero is read
    /// as one.
    pub dry_run_permits: usize,
    /// **The chain this one was recovered from**, where its genesis is a
    /// recovery (`engine_node::EdetRecovery`): served on `/network` to every
    /// caller, as `pauses` is, since a halt and the recovery off it are the
    /// chain's. `None` on a chain a ceremony founded.
    pub recovered_from: Option<RecoveredFrom>,
}

/// **What a harness bends in how a validator answers its partner**, read from
/// the environment at boot and refused there on a release build of a real
/// chain, like every harness override (`engine_node::refuse_harness_overrides`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Faults {
    /// `EDET_CORRIDOR_LIE`: the corridor send and mirror views answer another
    /// body (`views::corridor_lie`), attested as any answer is: a lying
    /// validator whose signature verifies.
    pub corridor_lie: bool,
    /// `EDET_ATTEST_LAG_BLOCKS`: answers are attested this many blocks below
    /// the head, as a validator catching up would answer.
    pub attest_lag_blocks: u64,
}

/// The old chain a recovered one copies, as `/network` serves it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveredFrom {
    /// The old chain's id.
    pub chain_id: String,
    /// The height of the certified state copied: the last block the
    /// recovery's bundle certifies.
    pub height: u64,
    /// That state's commitment, as `/head` served it at that height.
    pub app_hash: [u8; 32],
    /// The calendar day the recovery is dated.
    pub day: u64,
}

/// **The permits a node computes dry runs and cold capacity pages under unless
/// the operator names another number** (`Config::dry_run_permits`): half the
/// cores the process may run on, and never fewer than one.
pub fn default_dry_run_permits() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get() / 2).max(1)
}

/// Seed a dev genesis: `members` founding economic members, all Active.
/// Each founder's on-ledger key derives from a real BIP39 recovery phrase
/// (published dev entropy — see `block::dev_phrase`): a founder is entered
/// through the ordinary restore-from-phrase flow, and signatures verify
/// like anyone else's.
pub fn dev_genesis(members: u8) -> edet_state::State {
    let mut st = edet_state::State::default();
    for i in 0..members {
        let key = crate::block::pubkey_of(&crate::block::dev_secret(i));
        // Every dev founder is also a founding seed member. Without a seed
        // the chain is inert by arithmetic — no source arc means no capacity,
        // nothing conferrable, no stake ever written — so a dev ledger with no
        // seed member would make every test measure the same zero, and pass.
        let Ok(id) = st.add_seed_member(vec![key], DEV_SEED) else { continue };
        // Seed every founder as a genesis validator too, or the ledger's
        // validator set would be empty while blocks commit — governance's
        // validator bookkeeping (Tx::ValidatorPower, Suspend/Unsuspend) would
        // have nothing real to act on, and the "validators are active members"
        // invariant (state::invariants::audit) would hold only vacuously.
        //
        // It is also the trap this branch paid for twice: EVERY founder is a
        // validator here, so a harness that acts as a founder cannot tell a
        // validator-privileged rule from an ordinary one. A test of such a
        // rule must admit a real member and assert `is_validator == false`
        // first — see `just e2e`.
        let _ = st.set_consensus_key(id, crate::block::pubkey_of(&crate::block::dev_consensus_secret(id as u8)));
        let _ = st.set_genesis_validator(id, 1);
    }
    st
}

/// The seed each dev founder declares. A round number well above
/// `v_base`, so dev traffic exercises the COVERED path rather than falling to
/// the uncovered tier and quietly testing nothing.
pub const DEV_SEED: f64 = 25_000.0;

/// Build a node without starting anything — for an embedder (the Tauri
/// backend) that wants to hold the `Arc<Node>` and read it in-process. Opens
/// the durable replica when `cfg.data_dir` is set; fails only if that
/// store exists and is unreadable (a fresh directory is fine).
///
/// **The thread that built it gives back what the replay searched with**
/// (`flow::release_thread_scratch`): the boot thread replays every block
/// above the snapshot and audits it, then waits on the node for the life of
/// the process, and would otherwise keep its high-water networks for good.
pub fn build(cfg: Config, genesis: edet_state::State) -> Result<std::sync::Arc<Node>, crate::replica::ReplicaError> {
    let node = Node::open(cfg, genesis);
    edet_kernel::flow::release_thread_scratch();
    node
}

/// Bind host for the listener: loopback unless the config opts into every
/// interface (see `Config::bind_all`).
fn bind_host(cfg: &Config) -> &'static str {
    if cfg.bind_all {
        "0.0.0.0"
    } else {
        "127.0.0.1"
    }
}

/// Start the client HTTP API for a node whose blocks the embedded Malachite
/// engine (`engine_node::EdetApp`) decides — the engine drives this very
/// `Arc<Node>`. Binds `http::client_router` and starts nothing else: the only
/// writer of blocks into this core is the engine's `Decided` handler
/// (`NodeCore::commit_decided`).
///
/// This is what lets a browser UI (`just dev`) talk to a real BFT node over
/// the ordinary HTTP API — reads, `/tx` submit, the pending pool.
/// Returns once bound; serving continues on a spawned task.
pub async fn spawn_client(node: std::sync::Arc<Node>, limits: ListenerLimits) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind((bind_host(&node.cfg), node.cfg.listen_port)).await?;
    spawn_client_on(node, listener, limits)
}

/// `spawn_client` on a listener the caller already bound — a test binds port
/// 0 and reads the port the OS chose, so two tests never contend for one and
/// a server leaked by an earlier run cannot fail one for a reason that has
/// nothing to do with the code.
pub fn spawn_client_on(
    node: std::sync::Arc<Node>,
    listener: tokio::net::TcpListener,
    limits: ListenerLimits,
) -> std::io::Result<()> {
    let keying = listener::Keying {
        v6_prefix: node.cfg.ipv6_source_prefix,
        coarse_factor: node.cfg.ipv6_coarse_factor,
        count_loopback: false,
    };
    let app = http::client_router_with(node, &limits);
    tokio::spawn(listener::serve(listener, app, limits, keying));
    Ok(())
}
