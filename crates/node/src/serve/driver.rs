//! The async layer around the shared node core: the client ingress
//! (`submit`, the pending pool) and the gossip that carries what it accepts
//! to the other nodes' mempools. Locks are never held across an await — the
//! locked call decides what to send, and the send happens after the guard is
//! dropped.
//!
//! Consensus is NOT here. Blocks are decided by the embedded Malachite engine
//! (`engine_malachite`), which gossips consensus messages over its own libp2p
//! mesh and knows nothing about the mempool — so this `/p2p/tx` hop is what
//! lets a transaction submitted to one device be proposed by whichever node's
//! turn it is. It runs no consensus tick against the
//! same core; that is gone.

use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::block::SignedTx;

use super::core::NodeCore;
use super::pending::{PendingDeclineReq, PendingSignReq, SignOutcome};
use super::Config;

pub struct Node {
    pub cfg: Config,
    /// **The permits a dry run or a cold capacity page computes under**
    /// (`Config::dry_run_permits`, `heavy_permit`), so what many parties ask in
    /// the same second is bounded beside each party's own bucket.
    heavy: Arc<tokio::sync::Semaphore>,
    pub core: Mutex<NodeCore>,
    /// **What a read is answered from without the node lock**
    /// (`super::core::ReadSide`), the core's own: a route that only reads
    /// takes this, never `core`.
    pub reads: Arc<super::core::ReadSide>,
    /// The gossip client, every call bounded in time (`gossip_client`).
    pub client: reqwest::Client,
    /// Gossip posts in flight, per peer URL, bounded (`broadcast_wire`).
    gossip_slots: Mutex<std::collections::BTreeMap<String, Arc<GossipSlot>>>,
    /// `cfg.peers` less this node's own listener, resolved once at start.
    targets: Vec<String>,
    /// **Signs this node's posts to `/p2p/*`** (`super::p2p::Signer`) with the
    /// consensus key the ledger names for it. Unset on a node that validates
    /// for nobody, which posts nothing there and relays to its peers' public
    /// routes instead (`broadcast_wire`).
    pub gossip_signer: std::sync::OnceLock<super::p2p::Signer>,
    /// Each peer's consensus key as its own attested `/head` named it
    /// (`learn_peer_key`), which this node's posts to it are bound to.
    peer_keys: Mutex<std::collections::BTreeMap<String, PeerKey>>,
    /// Whether this node's last broadcast was signed (1) or relayed to the
    /// public routes (2), 0 before the first: what `note_gossip_mode` says
    /// when it moves.
    gossip_mode: std::sync::atomic::AtomicU8,
    /// The refusals answered on `/p2p/*`, said at each power of two
    /// (`super::p2p::RefusalLog`).
    pub(crate) p2p_refusals: super::p2p::RefusalLog,
    /// Signs an answer when a caller asks (`crate::attest`), with the key the
    /// ledger names for this validator. Unset on a node that validates for
    /// nobody, which then answers unsigned.
    pub attestor: std::sync::OnceLock<crate::attest::Attestor>,
    /// Opens a submission sealed to the consensus key that signs this node's
    /// answers (`super::sealed`, `http::SealedJson`), from the same key ring.
    /// Unset on a node that validates for nobody, which then refuses a sealed
    /// body and takes the plain one.
    pub agreement: std::sync::OnceLock<super::sealed::Agreement>,
    /// Signs a corridor view's answer under the other consensus keys the ring
    /// holds (`crate::attest::PRIOR_HEADER`). Unset where there is no ring.
    pub prior_attestor: std::sync::OnceLock<crate::attest::PriorAttestor>,
    /// Whether this node holds a consensus key a credential names
    /// (`crate::attest::HoldsKey`, `auth::Credential::check_node`). Unset on a
    /// node that validates for nobody, which refuses every credential that
    /// names a node.
    pub holds_key: std::sync::OnceLock<crate::attest::HoldsKey>,
    /// Signs the corridor service's reads of a partner with this validator's
    /// consensus key (`crate::attest::ReadSigner`). Unset on a node that
    /// validates for nobody, whose reads of a partner's corridor views are then
    /// anonymous, and answered 404.
    pub read_signer: std::sync::OnceLock<crate::attest::ReadSigner>,
    /// What a harness bends (`super::Faults`); unset everywhere else.
    pub faults: std::sync::OnceLock<super::Faults>,
    /// The rate each partner's ledger pays for its corridor to us, and its
    /// forwarding dial, as its validators last attested them to this node's
    /// corridor service (`crate::corridor::attested_rate`): this node's own
    /// word, served on `/corridors` as `partner_rate_ppb` and
    /// `partner_forwarding` (`views::corridors_on`).
    pub partner_rates: crate::corridor::PartnerRates,
    /// The corridor service running on this node, where one is
    /// (`crate::corridor::Service::serve_routes`): what answers a route
    /// search (`/corridor/route`, `crate::corridor::route_on`) with its own
    /// client and its cache. Held weakly, since the service holds the node.
    pub corridor_service: std::sync::OnceLock<std::sync::Weak<crate::corridor::Service>>,
    /// **How many transport sequence numbers the engine's proposal assemblies
    /// hold**, published by the engine's loop after each message
    /// (`publish_stream_sequences`) and read at a scrape (`gauges`): the loop's
    /// own table, which the node's lock does not guard.
    stream_sequences: std::sync::atomic::AtomicU64,
}

/// How long a dry run or a cold capacity page waits for a permit
/// (`Node::heavy_permit`) before the node answers 429 with `Retry-After: 1`.
pub(crate) const HEAVY_WAIT: std::time::Duration = std::time::Duration::from_millis(200);

/// The node core, locked. A plain guard for every caller; a test build also
/// counts, per thread, how many are held, so a probe can ask whether a
/// signature was verified under one (`lock_probe`).
pub struct NodeGuard<'a> {
    guard: std::sync::MutexGuard<'a, NodeCore>,
}

impl std::ops::Deref for NodeGuard<'_> {
    type Target = NodeCore;
    fn deref(&self) -> &NodeCore {
        &self.guard
    }
}

impl std::ops::DerefMut for NodeGuard<'_> {
    fn deref_mut(&mut self) -> &mut NodeCore {
        &mut self.guard
    }
}

#[cfg(test)]
impl Drop for NodeGuard<'_> {
    fn drop(&mut self) {
        lock_probe::leave();
    }
}

/// **Which signatures were verified, and which page rows built, under the
/// node lock**, counted where the one verification function runs
/// (`pending::ed25519_verify`) and where a listing builds a row
/// (`views::contracts_page`, `views::members_page`) — a count a probe reads at
/// any speed, on any box, where a timing would be a figure. And how many times
/// the node lock was taken, and how many whole-ledger copies were published
/// (`NodeCore::publish`): once per block that wrote, at its commit, or by the
/// first read where none was.
///
/// Per thread, like the lock it watches: a guard is never held across an
/// await, so whatever runs under one does so on the thread holding it, and
/// a `#[tokio::test]` serves its node on its own thread (the default
/// current-thread runtime), so its counts are its own whatever runs beside it.
#[cfg(test)]
pub(crate) mod lock_probe {
    use std::cell::Cell;

    thread_local! {
        static HELD: Cell<usize> = const { Cell::new(0) };
        static VERIFIED: Cell<usize> = const { Cell::new(0) };
        static UNDER_LOCK: Cell<usize> = const { Cell::new(0) };
        static ROWS: Cell<usize> = const { Cell::new(0) };
        static ROWS_UNDER_LOCK: Cell<usize> = const { Cell::new(0) };
        static COPIES: Cell<usize> = const { Cell::new(0) };
        static TAKEN: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn enter() {
        HELD.with(|h| h.set(h.get() + 1));
        TAKEN.with(|t| t.set(t.get() + 1));
    }

    /// How many times the node lock was taken on this thread so far.
    pub(crate) fn taken() -> usize {
        TAKEN.with(|t| t.get())
    }

    pub(super) fn leave() {
        HELD.with(|h| h.set(h.get().saturating_sub(1)));
    }

    fn held() -> bool {
        HELD.with(|h| h.get()) > 0
    }

    pub(crate) fn verified() {
        VERIFIED.with(|v| v.set(v.get() + 1));
        if held() {
            UNDER_LOCK.with(|u| u.set(u.get() + 1));
        }
    }

    /// `(verified, of which under the lock)` on this thread so far.
    pub(crate) fn counts() -> (usize, usize) {
        (VERIFIED.with(|v| v.get()), UNDER_LOCK.with(|u| u.get()))
    }

    pub(crate) fn row() {
        ROWS.with(|r| r.set(r.get() + 1));
        if held() {
            ROWS_UNDER_LOCK.with(|u| u.set(u.get() + 1));
        }
    }

    /// `(page rows built, of which under the lock)` on this thread so far.
    pub(crate) fn rows() -> (usize, usize) {
        (ROWS.with(|r| r.get()), ROWS_UNDER_LOCK.with(|u| u.get()))
    }

    pub(crate) fn copied() {
        COPIES.with(|c| c.set(c.get() + 1));
    }

    /// Whole-ledger copies taken on this thread so far.
    pub(crate) fn copies() -> usize {
        COPIES.with(|c| c.get())
    }
}

impl Node {
    /// Lock the node core, tolerating a previously poisoned mutex: a
    /// panic under the lock in one handler must not brick every other
    /// caller (HTTP handler, IPC command, consensus tick) — take the
    /// guard's inner value rather than propagating the poison. The state
    /// machine's `apply` never panics, so a poisoned core is never left
    /// mid-mutation.
    /// **What a read builds its answer from, with no node lock**: the copy of
    /// the ledger the last commit that wrote published and the figures of the
    /// last commit (`ReadSide::base`). Only where no copy of the published
    /// generation was taken yet — a node just opened, a test that wrote its
    /// ledger itself — is one taken, under the lock (`NodeCore::read_base`).
    pub fn read_base(&self) -> super::core::ReadBase {
        match self.reads.base() {
            Some(base) => base,
            None => self.lock().read_base(),
        }
    }

    pub fn lock(&self) -> NodeGuard<'_> {
        let guard = self.core.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(test)]
        lock_probe::enter();
        NodeGuard { guard }
    }

    pub fn new(cfg: Config, genesis: edet_state::State) -> Arc<Node> {
        let core = NodeCore::new(cfg.index, genesis).with_ipv6_coarse_factor(cfg.ipv6_coarse_factor);
        let permits = cfg.dry_run_permits.max(1);
        let targets = gossip_targets(&cfg.peers, cfg.listen_port);
        Arc::new(Node {
            reads: core.reads.clone(),
            core: Mutex::new(core),
            heavy: Arc::new(tokio::sync::Semaphore::new(permits)),
            client: gossip_client(),
            gossip_slots: Default::default(),
            cfg,
            targets,
            gossip_signer: std::sync::OnceLock::new(),
            peer_keys: Default::default(),
            gossip_mode: Default::default(),
            p2p_refusals: Default::default(),
            attestor: std::sync::OnceLock::new(),
            agreement: std::sync::OnceLock::new(),
            prior_attestor: std::sync::OnceLock::new(),
            holds_key: std::sync::OnceLock::new(),
            read_signer: std::sync::OnceLock::new(),
            faults: std::sync::OnceLock::new(),
            partner_rates: Default::default(),
            corridor_service: std::sync::OnceLock::new(),
            stream_sequences: Default::default(),
        })
    }

    /// Build a node, opening a durable replica under `cfg.data_dir` when set
    /// instead of always starting in-memory like `new`.
    pub fn open(cfg: Config, genesis: edet_state::State) -> Result<Arc<Node>, crate::replica::ReplicaError> {
        let mut core = NodeCore::open(
            cfg.index,
            genesis,
            cfg.data_dir.as_deref(),
            cfg.snapshot_interval,
            cfg.prune_margin_blocks,
        )?
        .with_ipv6_coarse_factor(cfg.ipv6_coarse_factor);
        // **The node writes each snapshot beside the commit**, so the commit
        // at a snapshot height holds the node lock for no encode and no write
        // (`Replica::snapshot_beside`).
        core.replica.write_snapshots_beside();
        let permits = cfg.dry_run_permits.max(1);
        let targets = gossip_targets(&cfg.peers, cfg.listen_port);
        Ok(Arc::new(Node {
            reads: core.reads.clone(),
            core: Mutex::new(core),
            heavy: Arc::new(tokio::sync::Semaphore::new(permits)),
            client: gossip_client(),
            gossip_slots: Default::default(),
            cfg,
            targets,
            gossip_signer: std::sync::OnceLock::new(),
            peer_keys: Default::default(),
            gossip_mode: Default::default(),
            p2p_refusals: Default::default(),
            attestor: std::sync::OnceLock::new(),
            agreement: std::sync::OnceLock::new(),
            prior_attestor: std::sync::OnceLock::new(),
            holds_key: std::sync::OnceLock::new(),
            read_signer: std::sync::OnceLock::new(),
            faults: std::sync::OnceLock::new(),
            partner_rates: Default::default(),
            corridor_service: std::sync::OnceLock::new(),
            stream_sequences: Default::default(),
        }))
    }

    /// **A permit to compute a dry run or a cold capacity page**, or `None`
    /// where none came free inside `HEAVY_WAIT`: the caller answers 429 and
    /// does no work. The permit is held for the whole computation, which runs
    /// on a blocking thread (`tokio::task::spawn_blocking`) and not on the
    /// worker that serves the engine's and every other client's requests.
    pub(crate) async fn heavy_permit(&self) -> Option<tokio::sync::OwnedSemaphorePermit> {
        tokio::time::timeout(HEAVY_WAIT, self.heavy.clone().acquire_owned())
            .await
            .ok()?
            .ok()
    }

    /// The block timestamp a fresh proposal would carry. Public so the
    /// dry-run check endpoint (`/tx/check`) evaluates a transaction at the
    /// same clock the block including it would.
    ///
    /// Real time, floored by the last committed block's timestamp, as the
    /// last commit published it (`ReadSide`), so a device with a slow or
    /// skewed clock never reads back a moment that moves backward. The economic constants are denominated in wall-clock
    /// durations (30/90 EPOCHS), not in block counts, so this must be a real
    /// clock. A second, logical source here — `(head+1) *
    /// epoch_secs` — for the deterministic dev-cluster tests; it went with
    /// the consensus that needed it.
    pub fn propose_time(&self) -> u64 {
        let last_time = self.reads.published().last_time_secs();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(last_time);
        now.max(last_time + 1)
    }

    /// **What the metrics page says of this node** (`Gauges`): the core's
    /// figures under one short lock, and the corridor service's last read of
    /// each partner's line, taken before it so the two locks are never held
    /// together.
    pub fn gauges(&self) -> super::Gauges {
        let lines = self
            .corridor_service
            .get()
            .and_then(std::sync::Weak::upgrade)
            .map(|service| service.line_reads())
            .unwrap_or_default();
        let mut gauges = self.lock().gauges();
        gauges.stream_sequences = self.stream_sequences.load(std::sync::atomic::Ordering::Relaxed);
        for corridor in &mut gauges.corridors {
            corridor.line = lines.get(&corridor.partner).copied();
        }
        gauges
    }

    /// The engine's count of the sequence numbers its proposal assemblies hold
    /// (`engine_malachite::PartStreams::sequences`), for the metrics page.
    pub fn publish_stream_sequences(&self, held: usize) {
        self.stream_sequences.store(held as u64, std::sync::atomic::Ordering::Relaxed);
    }

    /// Peer base URLs excluding this node's own.
    fn peer_urls(&self) -> Vec<String> {
        self.targets.clone()
    }

    /// The validators this node gossips with: `--client-peers` less its own
    /// listener.
    pub fn targets(&self) -> &[String] {
        &self.targets
    }

    /// **Say how this node gossips, when that changes**: signed to `/p2p/*`
    /// (`signs`), or relayed to the peers' public routes because the ledger
    /// names no consensus key it holds. Said at boot by `engine_node` for a
    /// node the set does not name, and again at each change after it: a
    /// follower the set seats, a validator it retires.
    pub fn note_gossip_mode(&self, signs: bool) {
        let new = if signs { 1 } else { 2 };
        let old = self.gossip_mode.swap(new, std::sync::atomic::Ordering::Relaxed);
        if old == new || (old == 0 && signs) {
            return;
        }
        if signs {
            say!(
                "gossip: the validator set names a consensus key this node holds, so it signs its /p2p/ posts with it"
            );
        } else {
            say!(
                "gossip: the validator set names no consensus key this node holds, so it posts nothing to /p2p/; what \
                 its clients submit is relayed to its peers' /tx, /pending/sign and /pending/decline, priced there as \
                 any client's"
            );
        }
    }

    /// The consensus key a post to `base` is bound to, where this node has
    /// learnt it; `None` otherwise, and the peer's attested `/head` asked
    /// (`learn_peer_key`) under one of its gossip permits where it has not
    /// been asked in `PEER_KEY_RETRY`.
    fn peer_key(self: &Arc<Self>, base: &str, slot: &GossipSlot) -> Option<edet_state::types::Key> {
        let now = std::time::Instant::now();
        {
            let keys = self.peer_keys.lock().unwrap_or_else(|e| e.into_inner());
            match keys.get(base) {
                Some(PeerKey::Known(key)) => return Some(*key),
                Some(PeerKey::Unknown { retry }) if now < *retry => return None,
                _ => {}
            }
        }
        let Ok(permit) = slot.permits.clone().try_acquire_owned() else { return None };
        self.peer_keys
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(base.to_string(), PeerKey::Unknown { retry: now + PEER_KEY_RETRY });
        let (node, base) = (self.clone(), base.to_string());
        tokio::spawn(async move {
            if let Some(key) = learn_peer_key(&node, &base).await {
                node.peer_keys
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(base, PeerKey::Known(key));
            }
            drop(permit);
        });
        None
    }

    /// Forget the key learnt for `base`, which refused a post bound to it as
    /// signed for another node: asked again at the next post.
    fn forget_peer_key(&self, base: &str) {
        self.peer_keys.lock().unwrap_or_else(|e| e.into_inner()).remove(base);
    }
}

/// What this node knows of a peer's consensus key (`Node::peer_key`).
#[derive(Clone, Copy)]
enum PeerKey {
    /// The key the peer's own attested `/head` named.
    Known(edet_state::types::Key),
    /// Asked and not (yet) named: asked again from `retry`.
    Unknown { retry: std::time::Instant },
}

/// How long a peer that named no key (a follower, a node down, a node of
/// another build) goes before its `/head` is asked again.
const PEER_KEY_RETRY: std::time::Duration = std::time::Duration::from_secs(60);

/// The most bytes of a peer's `/head` read to learn its key.
const MAX_HEAD_BYTES: usize = 64 * 1024;

/// **The consensus key a peer's node signs its answers with**: its `/head`
/// asked with a fresh nonce, the attestation it answers with
/// (`crate::attest::ATTEST_HEADER`) verified over the bytes that arrived, on
/// this node's chain. `None` where it answers unsigned (it validates for
/// nobody), on another chain, or not at all.
async fn learn_peer_key(node: &Node, base: &str) -> Option<edet_state::types::Key> {
    let nonce = crate::corridor::fresh_nonce();
    let nonce_hex: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
    let mut res = node
        .client
        .get(format!("{}/head", base.trim_end_matches('/')))
        .header(crate::attest::NONCE_HEADER, nonce_hex)
        .send()
        .await
        .ok()?;
    if !res.status().is_success() {
        return None;
    }
    let header = res.headers().get(crate::attest::ATTEST_HEADER)?.to_str().ok()?.to_string();
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await.ok()? {
        if body.len() + chunk.len() > MAX_HEAD_BYTES {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    let (height, key, signature) = crate::corridor::parse_attest(&header)?;
    let digest = crate::attest::attest_digest(node.reads.chain_id(), height, "GET", "/head", &nonce, &body);
    super::pending::ed25519_verify(&key, &digest, &signature).then_some(key)
}

/// The gossip targets in `peers`: every entry but the one naming this node.
///
/// **The list is a set, recognised by address, never by position.** It was
/// indexed by the node's member id, which is its position only while the set
/// is the genesis roll in genesis order: a validator seated later, or one
/// retired from the middle, skipped a live peer's entry and posted to itself.
/// Posting to itself is not free either — a pending co-signature is charged
/// to the signer's bucket before the pool finds it a duplicate, so every one
/// would be charged twice here.
///
/// An entry is this node when its port is our client port and its host
/// resolves to an address of this host. A name that does not resolve is kept:
/// the failure is a request to ourselves, never a peer dropped.
pub fn gossip_targets(peers: &[String], listen_port: u16) -> Vec<String> {
    peers.iter().filter(|u| !names_own_listener(u, listen_port)).cloned().collect()
}

fn names_own_listener(url: &str, listen_port: u16) -> bool {
    use std::net::ToSocketAddrs;
    let (rest, default_port) = match (url.strip_prefix("http://"), url.strip_prefix("https://")) {
        (Some(r), _) => (r, 80),
        (_, Some(r)) => (r, 443),
        _ => return false,
    };
    let authority = rest.split('/').next().unwrap_or(rest);
    // `host:port`, `[v6]:port`, or a bare host on the scheme's port.
    let with_port = match authority.rsplit_once(':') {
        Some((_, p)) if !authority.ends_with(']') && p.parse::<u16>().is_ok() => authority.to_string(),
        _ => format!("{authority}:{default_port}"),
    };
    let Ok(addrs) = with_port.to_socket_addrs() else { return false };
    addrs.into_iter().any(|a| {
        a.port() == listen_port
            && (a.ip().is_loopback() || std::net::TcpListener::bind(std::net::SocketAddr::new(a.ip(), 0)).is_ok())
    })
}

/// Wire form of a gossip message between nodes. Transactions and pending-pool
/// signatures only: consensus messages are Malachite's, over its own mesh, and
/// never travel this way.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum Wire {
    Tx { tx: SignedTx },
    PendingSign { req: PendingSignReq },
    PendingDecline { req: PendingDeclineReq },
}

impl Wire {
    fn path(&self) -> &'static str {
        match self {
            Wire::Tx { .. } => "/p2p/tx",
            Wire::PendingSign { .. } => "/p2p/pending-sign",
            Wire::PendingDecline { .. } => "/p2p/pending-decline",
        }
    }

    /// **The public route that takes the same thing, and its body**: what a
    /// node the set does not name posts instead (`broadcast_wire`), where it is
    /// verified and priced as any client's submission. Each calls the same
    /// driver function its `/p2p/*` twin does.
    fn public(&self) -> (&'static str, Vec<u8>) {
        let (path, body) = match self {
            Wire::Tx { tx } => ("/tx", serde_json::to_vec(tx)),
            Wire::PendingSign { req } => ("/pending/sign", serde_json::to_vec(req)),
            Wire::PendingDecline { req } => ("/pending/decline", serde_json::to_vec(req)),
        };
        (path, body.unwrap_or_default())
    }
}

/// Queue a transaction into the node and gossip it if newly accepted. Shared
/// by the HTTP handler and the Tauri IPC command. Returns whether it queued,
/// and where it did not, the code of the screen that refused it
/// (`serve::refusal`). The ingress gate: every claimed signer must have
/// actually signed the transaction digest, or the submission is dropped.
pub async fn submit(node: &Arc<Node>, tx: SignedTx) -> Result<(), super::refusal::Refused> {
    // `is_authenticated` is signature verification PLUS the empty-signer rule (an empty signer
    // set is only legitimate for the permissionless cranks, MarkExpired and
    // RotateFinalize) — the same single rule every consensus driver applies
    // to a peer's block via `Block::verify_txs`, so a transaction this
    // ingress would refuse cannot enter by being proposed instead.
    //
    // The `allow_unsigned` harness hatch waives the SIGNATURE half only: the empty-signer rule
    // holds even there, because a shell smoke test can name signers it cannot
    // sign for, and accountability-free transactions must not exist on any
    // path.
    // Bound the verification work BEFORE paying for any of it. `verify` runs
    // one curve operation per claimed signer, `signers` is caller-supplied,
    // and the per-signer bucket keys on a signer only once one verified — so
    // an unauthenticated request could buy thousands of verifications
    // (measured: 118 ms for one 1.38 MB body, answered `200 OK`). No
    // legitimate envelope comes near this many parties; the transport's body
    // cap (`http::MAX_BODY_BYTES`) and the per-source price of a body
    // (`http::read_cost`) bound the same attack by size, and this bounds it
    // in the unit that costs. Verified off the node lock, its chain id read
    // under a short one.
    if tx.signers.len() > super::http::MAX_SIGNERS || tx.signatures.len() > super::http::MAX_SIGNERS {
        return Err(super::refusal::ET_ING_TOO_LARGE);
    }
    let authenticated = if node.cfg.allow_unsigned {
        !tx.signers.is_empty() || crate::block::is_permissionless(&tx.tx)
    } else {
        tx.is_authenticated(node.reads.chain_id())
    };
    if !authenticated {
        return Err(super::refusal::ET_SIG_UNVERIFIED);
    }
    // **A corridor crank's evidence is verified here, off the lock, and only
    // once it is worth it**: a duplicate and a crank the ledger would refuse on
    // what costs no curve operation (`corridor::screen_crank`) are answered
    // under a short lock first, so junk pays for neither the signatures nor a
    // token (`NodeCore::submit` asks the same screen again before the bucket).
    // **A mirror's too** (`corridor::screen_mirror`), before the bond gate
    // verifies them again under the lock: junk evidence a seller signed
    // never costs the lock a curve operation.
    if let Some((partner, evidence)) = corridor_evidence(&tx.tx) {
        {
            let core = node.lock();
            if core.mempool.holds(&tx) || core.mempool.holds_crank_of(&tx.tx) {
                return Err(super::refusal::ET_ING_DUPLICATE);
            }
            edet_state::corridor::screen_crank(&core.replica.state, &tx.tx).map_err(|e| e.0)?;
            edet_state::corridor::screen_mirror(&core.replica.state, &tx.tx).map_err(|e| e.0)?;
        }
        if !edet_state::corridor::signatures_hold(partner, evidence) {
            return Err(edet_state::errors::ET_COR_EVIDENCE);
        }
    }
    let queued = node.lock().submit(tx.clone());
    if queued.is_ok() {
        broadcast_wire(node, Wire::Tx { tx }).await;
    }
    queued
}

/// The partner and the evidence of the five corridor cranks and of a mirror:
/// what a node verifies off its lock before it spends a token on an envelope
/// that signs nothing, or the lock on evidence a seller signed.
fn corridor_evidence(tx: &edet_state::Tx) -> Option<(&str, &edet_state::types::Evidence)> {
    match tx {
        edet_state::Tx::CorridorRefuse { partner, evidence }
        | edet_state::Tx::CorridorSettle { partner, evidence }
        | edet_state::Tx::CorridorSetUpdate { partner, evidence }
        | edet_state::Tx::CorridorPartnerUnit { partner, evidence }
        | edet_state::Tx::CorridorForward { partner, evidence, .. }
        | edet_state::Tx::CorridorMirror { partner, evidence, .. } => Some((partner, evidence)),
        _ => None,
    }
}

/// **What `/tx` answers**, and a completing `/pending/sign` beside its own
/// fields: whether the envelope was queued, the code of the screen that
/// refused it where it was not (`refused`), and the hash its outcome is keyed
/// on. `queued` keeps its meaning, so a client that reads only it reads what
/// it always did.
pub fn submit_answer(outcome: Result<(), super::refusal::Refused>, hash: Option<String>) -> serde_json::Value {
    match outcome {
        Ok(()) => serde_json::json!({ "queued": true, "hash": hash }),
        Err(code) => serde_json::json!({ "queued": false, "refused": code, "hash": hash }),
    }
}

/// Record a signature on a multi-party proposal. Shared by the client
/// endpoint, the Tauri IPC command, and the peer gossip handler. New
/// signatures flood to peers like transactions; reaching the threshold
/// assembles the SignedTx and pushes it through the verified ingress.
pub async fn pending_sign(node: &Arc<Node>, req: PendingSignReq) -> serde_json::Value {
    let now = node.propose_time();
    // **The signatures are verified before the lock is taken**, against the
    // one fact they need from the ledger, its chain id: the request's own
    // signature over the envelope digest and the invitation it carries. The
    // pool's rules below then ask a scheme that answers from these
    // (`pending::PreVerified`), so no curve operation runs on the lock every
    // commit needs.
    let (chain_id, invite_signers) = {
        let core = node.lock();
        let st = &core.replica.state;
        let signers = req
            .invite
            .as_ref()
            .map(|inv| super::pending::invite_signers(st, &inv.key))
            .unwrap_or_default();
        (st.chain_id.clone(), signers)
    };
    let scheme = super::pending::PreVerified::check(super::pending::sign_candidates(&chain_id, &req, &invite_signers));
    let outcome = {
        let mut guard = node.lock();
        let core = &mut *guard;
        // The signature is checked BEFORE the request may occupy a
        // rate-limiter bucket. The limiter keys on `signer`, and this endpoint
        // is otherwise unauthenticated — so keying first let anyone mint
        // 10 000 junk signer values (measured: 244 ms) and fill a table that
        // nothing pruned, locking out every co-signer the node had not already
        // seen. Establishing that a real member really signed these bytes is
        // what makes a bucket cost something to claim.
        //
        // `PendingPool::sign` re-checks by calling the same function rather
        // than trusting this one, so the door and the room enforce one rule.
        let state = &core.replica.state;
        let Some(digest) = super::pending::request_digest(state, &req) else {
            return serde_json::json!({ "ok": false, "error": "undigestable transaction" });
        };
        let mut pool = core.reads.pending();
        // A signer with no account may claim a bucket only against an entry a
        // MEMBER already opened naming that exact key — the newcomer co-signing
        // their own first trade — or on a member's INVITATION, in which case
        // the bucket it spends is that member's (`pending::invited_by`).
        // Without this half, "a real signature" would be free again: keys
        // cost nothing, so anyone could mint them and fill the limiter table,
        // which is the flood the check above exists to stop.
        let Some(party) = super::pending::verified_signer(&scheme, state, &req, &digest) else {
            return serde_json::json!({ "ok": false, "error": "bad signature or unknown signer key" });
        };
        // **A signature the pool already holds, or a digest it has closed,
        // is answered before any bucket is charged**, as `/tx` answers a
        // duplicate before its token: one valid body posted again is the
        // same signature, and a token spent on it was a free way to empty
        // its signer's bucket (or, for an invitation, the inviter's). A
        // closed digest keeps the refusal `sign` gives it: a declined
        // proposal is not reported as recorded.
        if let Some(why) = pool.closed(&digest, now) {
            return serde_json::json!({ "ok": false, "error": why });
        }
        if pool.holds_signature(&digest, &req.signer) {
            return serde_json::json!({ "ok": true, "completed": false, "already": true });
        }
        let bucket = match party {
            p @ edet_state::types::Party::Key(_) if !pool.awaits(&digest, &p) => {
                match super::pending::invited_by(&scheme, state, &req, now) {
                    // The inviter's bucket is charged only for an opening the
                    // pool will take: the inviter's own co-signatures spend
                    // the same bucket, and a request the cap then refused
                    // was a free way to empty it (`refuses_invited_open`).
                    Some((inviter, inviter_key)) => {
                        match pool.refuses_invited_open(&digest, &req.signer, inviter, now) {
                            Some(why) => return serde_json::json!({ "ok": false, "error": why }),
                            None => inviter_key,
                        }
                    }
                    None => {
                        return serde_json::json!({
                            "ok": false,
                            "error": "a key with no account may open a proposal only on a member's invitation",
                        })
                    }
                }
            }
            _ => req.signer,
        };
        if !core.pending_limiter.allow(&bucket) {
            return serde_json::json!({ "ok": false, "error": "rate limited" });
        }
        pool.sign(&scheme, state, req.clone(), now)
    };
    match outcome {
        SignOutcome::Rejected(reason) => serde_json::json!({ "ok": false, "error": reason }),
        SignOutcome::Recorded { new } => {
            if new {
                broadcast_wire(node, Wire::PendingSign { req }).await;
            }
            serde_json::json!({ "ok": true, "completed": false })
        }
        SignOutcome::Complete(done) => {
            let stx: crate::block::SignedTx = (*done).into();
            broadcast_wire(node, Wire::PendingSign { req }).await;
            // The assembled envelope's hash, for the same reason `/tx` returns
            // one: the co-signer who completed it is the one who learns whether
            // it then committed.
            let hash = stx.hash().ok().map(|h| crate::block::hex32(&h));
            let mut answer = submit_answer(submit(node, stx).await, hash);
            answer["ok"] = serde_json::json!(true);
            answer["completed"] = serde_json::json!(true);
            answer
        }
    }
}

/// Decline a pending proposal (any required party or the initiator).
pub async fn pending_decline(node: &Arc<Node>, req: PendingDeclineReq) -> serde_json::Value {
    let Some(digest) = crate::block::unhex32(&req.digest) else {
        return serde_json::json!({ "ok": false, "error": "bad digest" });
    };
    // Verified before the lock is taken, like a co-signature: the decline
    // message is a function of the digest alone.
    let scheme = super::pending::PreVerified::check(vec![(
        req.signer,
        super::pending::decline_message(&digest).to_vec(),
        req.signature.clone(),
    )]);
    let changed = {
        let mut guard = node.lock();
        let core = &mut *guard;
        let declined = core
            .reads
            .pending()
            .decline(&scheme, &core.replica.state, digest, &req.signer, &req.signature);
        declined
    };
    if changed {
        broadcast_wire(node, Wire::PendingDecline { req }).await;
    }
    serde_json::json!({ "ok": changed })
}

/// How long a gossip post may take to connect, and in all. A peer behind a
/// firewall that drops packets never refuses a connection, and an unbounded
/// call to it holds a task and a descriptor for the kernel's whole retry
/// schedule, about two minutes.
const GOSSIP_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
const GOSSIP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Gossip posts one peer may have in flight. Each holds at most one
/// connection, so this bounds the descriptors a dead peer can hold at
/// `GOSSIP_IN_FLIGHT_PER_PEER × peers`, far inside the default soft limit of
/// 1,024; a live peer answers in milliseconds and never fills it at any rate
/// the chain can commit.
const GOSSIP_IN_FLIGHT_PER_PEER: usize = 32;

/// One peer's share of the gossip: its in-flight bound, how many envelopes
/// were dropped for it while the bound was full, and how many of its answers
/// refused a post.
pub struct GossipSlot {
    permits: Arc<tokio::sync::Semaphore>,
    dropped: std::sync::atomic::AtomicU64,
    refused: std::sync::atomic::AtomicU64,
}

/// The gossip client: a bounded connect and a bounded call (`GOSSIP_TIMEOUT`),
/// and a few idle connections kept per peer.
fn gossip_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(GOSSIP_CONNECT_TIMEOUT)
        .timeout(GOSSIP_TIMEOUT)
        .pool_max_idle_per_host(4)
        .build()
        .unwrap_or_default()
}

/// **Post `wire` to every peer, at most `GOSSIP_IN_FLIGHT_PER_PEER` posts
/// in flight to each.**
///
/// Every validator re-broadcasts what it accepts on `/p2p/*`, so every
/// accepted envelope is posted by every validator to every peer. One post a
/// task, unbounded, to a peer that never answers held a task and a
/// descriptor each for minutes, and at a modest rate every live validator
/// reached its descriptor limit at once — where the next certificate append
/// failed and the node halted. So a call is bounded in time
/// (`gossip_client`) and the posts to one peer in number: when that peer's
/// bound is full the envelope is NOT sent to it. Nothing is lost by that: the
/// other validators post the same envelope to it as well, a transaction
/// reaches the chain through any validator that holds it, and the block that
/// carries it reaches the slow peer by consensus or by sync. The drop is
/// counted and logged at each power of two, so a dead peer is visible.
///
/// **Each post is signed for its peer** (`super::p2p::sign_post`): a fresh
/// nonce, the second, and the peer's consensus key where this node has learnt
/// it (`Node::peer_key`), with the consensus key the ledger names for this
/// validator. **A node the ledger names no key of signs nothing and posts
/// nothing to `/p2p/*`**: it relays the same envelope to the peer's public
/// route (`Wire::public`), where it is verified and priced as a client's. A
/// refusal is counted and logged at each power of two, and one that says the
/// post was signed for another node forgets the key it was bound to.
async fn broadcast_wire(node: &Arc<Node>, wire: Wire) {
    let peers = node.peer_urls();
    if peers.is_empty() {
        return;
    }
    let path = wire.path();
    let Ok(body) = serde_json::to_vec(&wire) else { return };
    let chain_id = node.reads.chain_id();
    let now = super::auth::now_unix_secs();
    let mut public: Option<(&'static str, Vec<u8>)> = None;
    for base in &peers {
        let slot = node
            .gossip_slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(base.clone())
            .or_insert_with(|| {
                Arc::new(GossipSlot {
                    permits: Arc::new(tokio::sync::Semaphore::new(GOSSIP_IN_FLIGHT_PER_PEER)),
                    dropped: Default::default(),
                    refused: Default::default(),
                })
            })
            .clone();
        let Ok(permit) = slot.permits.clone().try_acquire_owned() else {
            let dropped = slot.dropped.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            if dropped.is_power_of_two() {
                say!(
                    "gossip to {base}: {dropped} envelope(s) not sent, {GOSSIP_IN_FLIGHT_PER_PEER} posts to it already \
                     waiting; it gets them from the other validators, and their blocks by consensus or sync"
                );
            }
            continue;
        };
        let signed = node.gossip_signer.get().and_then(|sign| {
            let to = node.peer_key(base, &slot);
            super::p2p::sign_post(sign, chain_id, to.as_ref(), "POST", path, &body, now)
        });
        node.note_gossip_mode(signed.is_some());
        let (url, body, headers) = match signed {
            Some(headers) => (format!("{base}{path}"), body.clone(), headers),
            None => {
                let (route, relayed) = public.get_or_insert_with(|| wire.public());
                (format!("{base}{route}"), relayed.clone(), Vec::new())
            }
        };
        let (node, base) = (node.clone(), base.clone());
        tokio::spawn(async move {
            if let Ok(res) = post_p2p(&node.client, &url, body, &headers).await {
                if !res.status().is_success() {
                    refused(&node, &base, &slot, &res);
                }
            }
            drop(permit);
        });
    }
}

/// A peer refused a post: counted, said at each power of two, and where it
/// was bound to a key the peer does not hold, that key forgotten.
fn refused(node: &Node, base: &str, slot: &GossipSlot, res: &reqwest::Response) {
    let code = res
        .headers()
        .get(super::p2p::P2P_REFUSED_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("no reason code")
        .to_string();
    if code == super::p2p::Refusal::WrongNode.code() {
        node.forget_peer_key(base);
    }
    let n = slot.refused.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    if n.is_power_of_two() {
        say!("gossip to {base}: {n} post(s) refused, the last {} ({code})", res.status());
    }
}

/// POST a gossip message to a peer with the headers its credential carries
/// (`super::p2p::sign_post`), none for a relay to a public route.
async fn post_p2p(
    client: &reqwest::Client,
    url: &str,
    body: Vec<u8>,
    headers: &[(&'static str, String)],
) -> Result<reqwest::Response, reqwest::Error> {
    let mut req = client.post(url).header("content-type", "application/json");
    for (name, value) in headers {
        req = req.header(*name, value);
    }
    req.body(body).send().await
}

#[cfg(test)]
mod gossip_bound_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use edet_state::tx::Tx;
    use edet_state::types::Party;

    use super::*;
    use crate::block::{counter_nonce, dev_secret, sign_tx, DEV_CHAIN_ID};
    use crate::serve::{build, dev_genesis};

    /// **A peer that never answers holds a bounded number of posts, and the
    /// gossip to the others goes on.** One configured peer accepts every
    /// connection and never answers, so a post to it holds its connection
    /// until the call's own bound gives up (`GOSSIP_TIMEOUT`): what a host
    /// that takes a request and stalls does. The other is a live peer
    /// counting what reaches its `/p2p/tx`. Each submission is queued, and the
    /// next waits until the live peer has the envelope: every one reaches it,
    /// the dead peer never holds more than its bound of connections at once,
    /// and every envelope it was owed is a post it accepted or one counted as
    /// not sent.
    ///
    /// Decided by the code, never by the box's speed: the dead peer counts
    /// what it holds itself, the live peer paces the loop, and the busiest
    /// signer (the smallest id of a pair, 60 of 150) stays inside its bucket
    /// with no refill.
    ///
    /// Mutation that bites: take the `try_acquire_owned` out of
    /// `broadcast_wire` (a post a task, as before), and the dead peer holds a
    /// connection per envelope.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_peer_that_never_answers_holds_a_bounded_number_of_posts() {
        use tokio::io::AsyncReadExt;

        let dead = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind the dead peer");
        let dead_url = format!("http://127.0.0.1:{}", dead.local_addr().expect("addr").port());
        let held = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let accepted = Arc::new(AtomicUsize::new(0));
        let (h, p, a) = (held.clone(), peak.clone(), accepted.clone());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = dead.accept().await {
                a.fetch_add(1, Ordering::SeqCst);
                p.fetch_max(h.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                let h = h.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    while matches!(socket.read(&mut buf).await, Ok(n) if n > 0) {}
                    h.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });

        let received = Arc::new(AtomicUsize::new(0));
        let counter = received.clone();
        let app = axum::Router::new().route(
            "/p2p/tx",
            axum::routing::post(move || {
                let counter = counter.clone();
                async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    "{}"
                }
            }),
        );
        let live = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind the live peer");
        let live_url = format!("http://127.0.0.1:{}", live.local_addr().expect("addr").port());
        tokio::spawn(async move { axum::serve(live, app).await });

        let cfg = Config {
            index: 0,
            listen_port: 0,
            peers: vec![live_url, dead_url.clone()],
            allow_unsigned: false,
            data_dir: None,
            snapshot_interval: 0,
            prune_margin_blocks: crate::replica::DEFAULT_PRUNE_MARGIN_BLOCKS,
            bind_all: false,
            cors_ports: vec![],
            trust_forwarded_for: false,
            ipv6_source_prefix: crate::serve::DEFAULT_IPV6_SOURCE_PREFIX,
            ipv6_coarse_factor: crate::serve::COARSE_SOURCE_FACTOR,
            dry_run_permits: crate::serve::default_dry_run_permits(),
            recovered_from: None,
        };
        let node = build(cfg, dev_genesis(5)).expect("a node");
        // Validator 0's node, signing as it, and holding both peers' keys
        // already: no `/head` is asked of the dead peer, so every connection
        // it takes is a post.
        let own = ed25519_dalek::SigningKey::from_bytes(&crate::block::dev_consensus_secret(0));
        let _ = node.gossip_signer.set(Box::new(move |digest| {
            use ed25519_dalek::Signer;
            Some((own.verifying_key().to_bytes(), own.sign(digest).to_bytes()))
        }));
        for (i, url) in node.targets().iter().enumerate() {
            node.peer_keys
                .lock()
                .unwrap()
                .insert(url.clone(), PeerKey::Known([i as u8 + 1; 32]));
        }

        // A hang, not a measurement: the live peer answers in a millisecond.
        let wait_for = |want: usize| {
            let received = received.clone();
            async move {
                let until = Instant::now() + Duration::from_secs(60);
                while received.load(Ordering::SeqCst) < want {
                    assert!(Instant::now() < until, "the live peer stopped receiving at {want}");
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            }
        };
        const N: usize = 150;
        let pairs: Vec<(u8, u8)> = (0..5u8)
            .flat_map(|s| (0..5u8).filter(move |&b| b != s).map(move |b| (s, b)))
            .collect();
        for n in 0..N {
            let (seller, buyer) = pairs[n % pairs.len()];
            let tx = Tx::Sale {
                seller: Party::Member(seller.into()),
                buyer: Party::Member(buyer.into()),
                amount: 30.0,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            };
            let stx = sign_tx(DEV_CHAIN_ID, tx, counter_nonce(n as u64), 30, &[dev_secret(buyer), dev_secret(seller)])
                .expect("sign");
            assert_eq!(submit(&node, stx).await, Ok(()), "submission {n} is queued whatever its gossip does");
            wait_for(n + 1).await;
        }

        assert_eq!(received.load(Ordering::SeqCst), N, "the live peer receives every envelope");
        let slot = node
            .gossip_slots
            .lock()
            .unwrap()
            .get(&dead_url)
            .cloned()
            .expect("the dead peer's slot");
        let dropped = slot.dropped.load(Ordering::Relaxed) as usize;
        let until = Instant::now() + Duration::from_secs(60);
        while accepted.load(Ordering::SeqCst) + dropped < N {
            assert!(Instant::now() < until, "a post the dead peer was sent never reached it");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(accepted.load(Ordering::SeqCst) + dropped, N, "every envelope is a post sent or one counted");
        let most = peak.load(Ordering::SeqCst);
        assert!(
            most <= GOSSIP_IN_FLIGHT_PER_PEER,
            "a dead peer holds at most its bound of posts: {most} at once, for {N} envelopes"
        );
        assert!(dropped > 0, "and past it the envelopes are counted as not sent");
    }
}
