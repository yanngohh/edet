//! The node: its handle and application, how it starts, and the process limits it sets.

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::{SigningKey, VerifyingKey};
use malachitebft_app_channel::app::config::DiscoveryConfig;
use malachitebft_app_channel::app::events::{RxEvent, TxEvent};
use malachitebft_app_channel::app::types::Keypair;
use malachitebft_app_channel::{
    ConsensusContext, EngineHandle, NetworkContext, NetworkIdentity, RequestContext, Signer as _, SyncContext,
    WalContext,
};
use multiaddr::Multiaddr;
use tokio::task::JoinHandle;

use crate::block::SignedTx;
use crate::engine_codec::EdetCodec;
use crate::engine_context::{EdetAddress, EdetContext, EdetSigningProvider, EdetValidatorSet, KeyRing};

use super::genesis::{genesis_state, genesis_warnings, refuse_published_dev_keys, EdetGenesis, EdetPrivateKeyFile};
use super::home::{check_protocol_stamp, node_home, refuse_permissive_key_file};
use super::identity::{check_against_ledger, drop_staged_claimed_elsewhere, resolve_member};
use super::metrics::{metrics_listener, register_node_gauges, serve_metrics, spawn_malloc_trim, MALLOC_TRIM_EVERY};
use super::peers::{
    admitted_peers, crowded_addresses, peer_id_in, peer_id_of_secret, resolve_peer_names, split_by_dialer,
    unregistered_peers,
};
use super::{env_u64, EdetConfig};

// ---------------------------------------------------------------------------
// The Node
// ---------------------------------------------------------------------------

/// The browser-facing HTTP API a Malachite validator optionally also serves
/// (`serve::spawn_client`). `None` on `EdetApp` means "consensus only": the
/// embedded Tauri app reads its in-process `Arc<Node>` over IPC and needs no
/// socket at all, and the cluster harness reads `status.json`.
#[derive(Clone, Debug, Default)]
pub struct ClientApi {
    /// TCP port for the client API.
    pub port: u16,
    /// Every validator's client base URL, in any order; an entry naming this
    /// node's own listener is skipped (`serve::driver::gossip_targets`), so
    /// every operator may pass the same list. These are TRANSACTION-gossip
    /// targets, not consensus peers:
    /// Malachite gossips consensus messages over its own libp2p mesh
    /// (`EdetConfig::consensus.p2p`), but knows nothing about the mempool, so a
    /// tx submitted to one node would otherwise only ever be proposed by that
    /// node. Empty = no tx gossip (a solo validator needs none).
    pub peers: Vec<String>,
    /// Extra localhost UI dev-server ports to allow over CORS, beyond the
    /// default 5173 (`serve::Config::cors_ports`).
    pub cors_ports: Vec<u16>,
    /// Bind on every interface instead of loopback (`serve::Config::bind_all`).
    pub bind_all: bool,
    /// See `serve::Config::trust_forwarded_for`.
    pub trust_forwarded_for: bool,
    /// See `serve::Config::ipv6_source_prefix`; `None` is its default, a /64.
    pub ipv6_source_prefix: Option<u8>,
    /// See `serve::Config::ipv6_coarse_factor`; `None` is its default, 32.
    pub ipv6_coarse_factor: Option<u16>,
    /// See `serve::ListenerLimits`.
    pub limits: crate::serve::ListenerLimits,
    /// See `serve::Config::dry_run_permits`; `None` is
    /// `serve::default_dry_run_permits()`.
    pub dry_run_permits: Option<usize>,
    /// Accept transactions at THIS node's ingress without checking their
    /// signatures (`serve::Config::allow_unsigned`) — the harness hatch for
    /// shell-scripted smokes, and the way a test stands up a genuinely
    /// misbehaving proposer.
    ///
    /// It cannot spread: consensus screens every proposal it did not build
    /// (`engine_malachite::screen`), so a block carrying what this node
    /// waved through is voted invalid by every honest peer and never
    /// commits. The node only wastes its own proposer turns.
    pub allow_unsigned: bool,
}

/// The edet Malachite application. Paths are resolved once (by the caller —
/// the binary's `malachite` subcommand, or `write_testnet` below) rather than
/// derived from `home_dir` internally, matching the vendored `App`'s own
/// `config_file`/`genesis_file`/`private_key_file` fields.
#[derive(Clone)]
pub struct EdetApp {
    pub home_dir: PathBuf,
    /// **How far back this node keeps its WAL**, in blocks — how long it may
    /// be down and still rejoin from a peer rather than from an operator
    /// carrying a snapshot. `--prune-margin-blocks` sets it; see
    /// `replica::DEFAULT_PRUNE_MARGIN_BLOCKS`.
    pub prune_margin_blocks: u64,
    pub config_file: PathBuf,
    pub genesis_file: PathBuf,
    pub private_key_file: PathBuf,
    /// Serve the browser-client HTTP API alongside consensus (`ClientApi`).
    pub client: Option<ClientApi>,
    /// A staged rotation key (`engine_context::KeyRing`).
    pub next_key_file: PathBuf,
    /// **Stop after committing this height**, with a snapshot written at it:
    /// the first step of a coordinated upgrade (`--halt-at`,
    /// `check_protocol_stamp`). A home already at or past it is refused at
    /// boot, since it has nothing left to commit before the upgrade.
    pub halt_at: Option<u64>,
    /// **`--metrics`: serve the engine's Prometheus page** on loopback
    /// (`metrics_listener`). Off unless asked for here or by `enabled = true`
    /// under `[metrics]` in `config.toml`.
    pub metrics: bool,
    /// `--metrics-port`: the port the page answers on, instead of the one
    /// `config.toml` carries.
    pub metrics_port: Option<u16>,
    /// Who this node is, once `start` has resolved it — what `get_address`
    /// answers upstream with. Shared across the clones upstream takes.
    resolved: std::sync::Arc<std::sync::Mutex<Option<EdetAddress>>>,
    /// The signer's keys and the ledger lookup, once `start` has built them —
    /// what `get_signing_provider` hands upstream.
    ring: std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<KeyRing>>>>,
}

pub struct EdetNodeHandle {
    /// The consensus loop (`engine_malachite::run`). It ends in `Err` when the
    /// ledger refused a decided block on an invariant — the fail-stop — and
    /// `EdetApp::run` turns that into the process's non-zero exit.
    pub app: JoinHandle<Result<(), String>>,
    pub engine: EngineHandle,
    pub tx_event: TxEvent<EdetContext>,
    /// The shared node the engine drives: the embedder (the Tauri app, tests)
    /// reads Malachite-committed state through `node.lock()` and submits
    /// client transactions via `serve::submit(&node, tx)` — the same
    /// `Arc<serve::Node>` the IPC/view surface uses, so the browser UI, the
    /// desktop app and the engine all read one node.
    pub node: std::sync::Arc<crate::serve::Node>,
}

impl EdetNodeHandle {
    pub fn subscribe(&self) -> RxEvent<EdetContext> {
        self.tx_event.subscribe()
    }

    /// Stop the node: the engine's actors, then the app loop.
    pub async fn shutdown(&self) -> eyre::Result<()> {
        crate::engine_halt::stop_on_purpose();
        self.engine.actor.kill_and_wait(None).await?;
        self.app.abort();
        self.engine.handle.abort();
        Ok(())
    }
}

impl EdetApp {
    /// An app over the home at `home_dir`, with the three file paths a home
    /// holds derived from it.
    ///
    /// `node_home` already names those three for the WRITE side, and every
    /// reader spelling them out again is one more place for a rename to leave
    /// half the tree looking in the old spot.
    pub fn at(home_dir: PathBuf, client: Option<ClientApi>) -> Self {
        let paths = node_home(&home_dir);
        EdetApp {
            config_file: paths.config,
            genesis_file: paths.genesis,
            private_key_file: paths.key,
            next_key_file: paths.next_key,
            home_dir,
            prune_margin_blocks: crate::replica::DEFAULT_PRUNE_MARGIN_BLOCKS,
            client,
            halt_at: None,
            metrics: false,
            metrics_port: None,
            resolved: Default::default(),
            ring: Default::default(),
        }
    }

    /// The consensus keys this home holds: the primary, then a staged
    /// rotation key if there is one. Both held to the 0600 rule.
    pub(crate) fn held_keys(&self) -> eyre::Result<Vec<SigningKey>> {
        let mut keys = vec![self.load_private_key(self.load_private_key_file()?)];
        if self.next_key_file.exists() {
            refuse_permissive_key_file(&self.next_key_file)?;
            let file: EdetPrivateKeyFile = serde_json::from_str(&fs::read_to_string(&self.next_key_file)?)
                .map_err(|e| eyre::eyre!("{} is not a consensus key file: {e}", self.next_key_file.display()))?;
            let staged = SigningKey::from_bytes(&file.secret);
            if staged.verifying_key() != keys[0].verifying_key() {
                keys.push(staged);
            }
        }
        Ok(keys)
    }

    /// Start the Malachite engine and return the handle (carrying the shared
    /// `serve::Node` for reads/submits), for an embedder or a test.
    pub async fn start_embedded(&self) -> eyre::Result<EdetNodeHandle> {
        self.start().await
    }

    pub fn get_home_dir(&self) -> PathBuf {
        self.home_dir.clone()
    }

    pub fn load_config(&self) -> eyre::Result<EdetConfig> {
        let raw = fs::read_to_string(&self.config_file)?;
        let mut config: EdetConfig = toml::from_str(&raw)?;
        resolve_peer_names(&mut config)?;
        // What this node dials is a function of its own key and the ids the
        // config names, decided here so that the transport never holds two
        // connections to one peer (`split_by_dialer`).
        let local = peer_id_of_secret(&self.load_private_key_file()?.secret);
        let (dials, dialed_by) = split_by_dialer(&local, &config.consensus.p2p.persistent_peers)?;
        for peer in &dialed_by {
            println!("peer {peer} dials this node and is not dialed: a pair keeps one connection, dialed by the lower peer id");
        }
        // **Only a peer this config names is let in**: upstream refuses any
        // other peer id once it identifies itself, whatever the firewall let
        // through. The refusal comes after the transport handshake, and a
        // peer that withholds its identity is never refused, so the firewall
        // stays the boundary and this is what holds behind it (`engine_halt`,
        // `tests/malachite_disclosure.rs`, `tests/malachite_flood.rs`).
        let listed_at: Vec<Multiaddr> = dials.iter().chain(&dialed_by).cloned().collect();
        config.consensus.p2p.persistent_peers = admitted_peers(dials, &dialed_by);
        config.consensus.p2p.persistent_peers_only = true;
        // **The transport keeps upstream's limits.** Before a peer identifies
        // itself nothing refuses it by name, so what bounds a peer that opens
        // connections and says nothing is the transport's own limits: four
        // times `num_inbound_peers` (upstream's fifty) pending and established
        // inbound connections, and the cap per address below. Sized to the set
        // they would hold fewer descriptors and make the flood that fills them
        // cheaper: thirty-two places at four validators fill from seven
        // addresses, two hundred take forty (`tests/malachite_flood.rs`).
        //
        // **The cap per address is left at upstream's** (`max_connections_per_ip`, 5),
        // which exempts nobody: validators that share an address, as a
        // loopback testnet's do, count against it together, so a set whose
        // highest-id validator has more than five peers at one address sets it
        // in `config.toml`.
        //
        // **The reconnect throttle is off.** Upstream exempts from it the
        // addresses of the persistent peers a node DIALS; a peer that dials this
        // node is listed by its id alone (`admitted_peers`), because an entry
        // carrying its address would be dialed as well, so on the highest-id
        // validator no address is exempt and a validator that restarted would
        // be refused for thirty seconds by every peer it dials
        // (`tests/malachite_flood.rs`).
        let discovery = &mut config.consensus.p2p.discovery;
        discovery.ip_throttle_duration = std::time::Duration::ZERO;
        let cap = discovery.max_connections_per_ip;
        for (address, peers) in crowded_addresses(&listed_at, cap) {
            say!(
                "WARN: {peers} of the peers listed in config.toml are at {address}, above the {cap} connections \
                 from one address that max_connections_per_ip admits: the validator they dial refuses the ones \
                 beyond it until the cap is raised in config.toml (doc/runbook.md, section 1)"
            );
        }
        Ok(config)
    }

    /// **Which member this node validates for** — what `start` resolved, or,
    /// asked before `start` (a test, a tool), the same resolution without the
    /// ledger: the home's declaration, else the genesis entry whose consensus
    /// key this is (`resolve_member`).
    ///
    /// Upstream's signature is infallible, so a home that names nobody panics
    /// here; `start` resolves first and returns the error instead.
    pub fn get_address(&self, pk: &VerifyingKey) -> EdetAddress {
        if let Some(address) = *self.resolved.lock().unwrap_or_else(|e| e.into_inner()) {
            return address;
        }
        let genesis = self
            .load_genesis()
            .expect("genesis file must be readable to resolve this node's own address");
        let declared = self.load_config().ok().and_then(|c| c.member);
        resolve_member(declared, &[pk.to_bytes()], &genesis).unwrap_or_else(|e| panic!("{e}"))
    }

    pub fn get_public_key(&self, pk: &SigningKey) -> VerifyingKey {
        pk.verifying_key()
    }

    pub fn get_keypair(&self, pk: SigningKey) -> Keypair {
        Keypair::ed25519_from_bytes(pk.to_bytes()).expect("a 32-byte Ed25519 secret is always a valid libp2p keypair")
    }

    pub fn load_private_key(&self, file: EdetPrivateKeyFile) -> SigningKey {
        SigningKey::from_bytes(&file.secret)
    }

    /// Read the consensus key file, **refusing one any other account on the
    /// host can read**.
    ///
    /// It was written with `fs::write`'s default mode — 0644 under a typical
    /// umask — and nothing ever looked at the mode again, so an unencrypted
    /// consensus key sat world-readable on a machine that answers the
    /// internet. Refused rather than silently repaired: a key that has been
    /// readable is a key that may already have been read, and `chmod`-ing it
    /// here would hide that from the operator who has to decide whether to
    /// rotate.
    pub fn load_private_key_file(&self) -> eyre::Result<EdetPrivateKeyFile> {
        refuse_permissive_key_file(&self.private_key_file)?;
        let raw = fs::read_to_string(&self.private_key_file)?;
        serde_json::from_str(&raw).map_err(Into::into)
    }

    pub fn get_signing_provider(&self, private_key: SigningKey) -> EdetSigningProvider {
        // Every consensus message this validator signs must bind to
        // its OWN genesis's chain id — read the same way `get_address`
        // above already reads the genesis file, rather than defaulting and
        // silently signing for the wrong network.
        let chain_id = self
            .load_genesis()
            .map(|g| g.chain_id)
            .unwrap_or_else(|_| crate::block::DEV_CHAIN_ID.to_string());
        match self.ring.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            Some(ring) => EdetSigningProvider::with_ring(private_key, chain_id, ring),
            None => EdetSigningProvider::new(private_key, chain_id),
        }
    }

    pub fn load_genesis(&self) -> eyre::Result<EdetGenesis> {
        let raw = fs::read_to_string(&self.genesis_file)?;
        serde_json::from_str(&raw).map_err(Into::into)
    }

    /// `load_genesis` once, at the start, saying what the file founds that
    /// its author may not have meant (`genesis_warnings`).
    fn load_genesis_noting(&self) -> eyre::Result<EdetGenesis> {
        let raw = fs::read_to_string(&self.genesis_file)?;
        let genesis: EdetGenesis = serde_json::from_str(&raw)?;
        for said in genesis_warnings(&raw, &genesis) {
            say!("{said}");
        }
        Ok(genesis)
    }

    pub async fn start(&self) -> eyre::Result<EdetNodeHandle> {
        // Before the engine exists: its safety hang must read as this node's
        // halt, never as a clean exit (`engine_halt`).
        crate::engine_halt::ensure_installed()?;
        let config = self.load_config()?;
        let corridors = config.corridors.clone();
        refuse_an_unbindable_listen_address(&config.consensus.p2p.listen_addr)?;
        // Bound before the store is opened and the engine exists, so a port
        // that cannot be had is a refusal at boot and not a page that never
        // answers (`metrics_listener`).
        let mut taken = vec![("the consensus listen address", tcp_port_of(&config.consensus.p2p.listen_addr))];
        if let Some(client) = &self.client {
            taken.push(("--client-port", Some(client.port)));
        }
        let metrics_at =
            metrics_listener(self.metrics, self.metrics_port, &config.metrics, &taken).map_err(|e| eyre::eyre!(e))?;
        if let Some(addr) = metrics_at {
            serve_metrics(addr).await?;
        }
        // Before the store is opened and anything is accepted: a process out
        // of descriptors fails its next append, so the limit it runs under
        // must hold everything it may hold at once (`descriptors_needed`).
        raise_descriptor_limit(descriptors_needed(self.client.as_ref(), &config.consensus.p2p.discovery))?;
        // Before the store is opened: a store this binary cannot vouch for is
        // not replayed, let alone extended.
        check_protocol_stamp(&self.home_dir)?;

        let mut keys = self.held_keys()?;
        let private_key = keys[0].clone();
        let publics: Vec<[u8; 32]> = keys.iter().map(|k| k.verifying_key().to_bytes()).collect();

        let genesis = self.load_genesis_noting()?;
        // The dev-key tripwire. `chain_id` exactly `DEV_CHAIN_ID` is this
        // crate's own marker for "a harness genesis" (every dev generator
        // below sets exactly that, and the test is exact — see
        // `is_dev_chain`) — anything else claims to be a real network, and a
        // real network signed by known, published entropy is not secured at
        // all: refuse to boot rather than let a testnet key end up
        // controlling real obligations.
        refuse_published_dev_keys(&genesis)?;
        refuse_harness_overrides(&genesis.chain_id, cfg!(debug_assertions), |name| std::env::var_os(name))?;
        // **Harness-only**, armed before the store replays a block: a `Sale`
        // of this many minor units pays its seller one more than it should,
        // in the function every block's envelopes go through, which the
        // invariants refuse (`tests/malachite_poison.rs`).
        if let Some(minor) = env_u64("EDET_POISON_SALE") {
            crate::replica::arm_poison_sale(minor);
            say!(
                "EDET_POISON_SALE={minor}: a sale of {minor} minor units breaks the invariants where it is applied (a \
                 harness override)"
            );
        }
        spawn_malloc_trim(
            env_u64("EDET_MALLOC_TRIM_MS")
                .filter(|&ms| ms > 0)
                .map_or(MALLOC_TRIM_EVERY, std::time::Duration::from_millis),
        );
        let own_address = resolve_member(config.member, &publics, &genesis)?;
        *self.resolved.lock().unwrap_or_else(|e| e.into_inner()) = Some(own_address);
        // **Harness-only**, like the clock shift below: this validator casts
        // nil in place of every precommit for a value, the vote a Byzantine
        // validator withholds after it joined a polka
        // (`tests/malachite_byzantine_vote.rs`).
        let ctx = if std::env::var_os("EDET_WITHHOLD_PRECOMMITS").is_some() {
            say!(
                "EDET_WITHHOLD_PRECOMMITS: this validator casts nil in place of every precommit for a value (a \
                 harness override)"
            );
            EdetContext::withholding_precommits_of(own_address)
        } else {
            EdetContext::default()
        };
        let state = genesis_state(&genesis)?;
        // A genesis whose set will not build is refused here, before any
        // store is opened; the set consensus runs is `ConsensusReady`'s.
        EdetValidatorSet::from_state(&state)
            .map_err(|e| eyre::eyre!("failed to build the initial validator set from genesis: {e}"))?;

        // The edet block store (WAL + snapshots), kept in its own
        // sub-directory: Malachite's own consensus WAL already lives at
        // `home_dir/wal` (`spawn_wal_actor`) — this is edet's separate,
        // higher-level durable log of decided blocks + state snapshots
        // (`store`), never the same files. Opened BEFORE the engine, because
        // what this node may sign is the replayed ledger's to say
        // (`check_against_ledger`, `KeyRing`), not the genesis's.
        // The embedder reads committed state and submits client txs through
        // this same handle — see `EdetNodeHandle`.
        let store_dir = self.home_dir.join("edet-store");
        let client = self.client.clone().unwrap_or_default();
        let cfg = crate::serve::Config {
            index: own_address.0 as usize,
            listen_port: client.port,
            peers: client.peers.clone(),
            allow_unsigned: client.allow_unsigned,
            data_dir: Some(store_dir.to_string_lossy().into_owned()),
            // Harness-only overrides, like `EDET_CONSENSUS_BASE_PORT`: an
            // engine test that has to reach the history floor cannot wait for
            // a day of blocks to be pruned. An operator sets
            // `--prune-margin-blocks`, which is what `client.prune_margin_
            // blocks` carries.
            snapshot_interval: env_u64("EDET_SNAPSHOT_INTERVAL").unwrap_or(128),
            prune_margin_blocks: env_u64("EDET_PRUNE_MARGIN_BLOCKS").unwrap_or(self.prune_margin_blocks),
            bind_all: client.bind_all,
            cors_ports: client.cors_ports.clone(),
            trust_forwarded_for: client.trust_forwarded_for,
            ipv6_source_prefix: client.ipv6_source_prefix.unwrap_or(crate::serve::DEFAULT_IPV6_SOURCE_PREFIX),
            ipv6_coarse_factor: client.ipv6_coarse_factor.unwrap_or(crate::serve::COARSE_SOURCE_FACTOR),
            dry_run_permits: client.dry_run_permits.unwrap_or_else(crate::serve::default_dry_run_permits),
            // A recovered chain says what it was recovered from, to every
            // caller (`/network`'s `recovered_from`).
            recovered_from: genesis.recovery.as_ref().map(|r| crate::serve::RecoveredFrom {
                chain_id: r.from_chain_id.clone(),
                height: r.height,
                app_hash: r.app_hash,
                day: r.day,
            }),
        };
        let node = crate::serve::build(cfg, state)
            .map_err(|e| eyre::eyre!("failed to open the edet node store at {}: {e}", store_dir.display()))?;
        if metrics_at.is_some() {
            register_node_gauges(&config.moniker, &node);
        }

        {
            let core = node.lock();
            if let Some(halt_at) = self.halt_at {
                if core.replica.height >= halt_at {
                    eyre::bail!(
                        "this home is at height {} and --halt-at names {halt_at}: it has nothing left to commit \
                         before the upgrade. Run `edet-node malachite upgrade --home {}` with the new binary and \
                         start it without --halt-at",
                        core.replica.height,
                        self.home_dir.display()
                    );
                }
            }
            keys = drop_staged_claimed_elsewhere(own_address, keys, &core.replica.state);
            let publics: Vec<[u8; 32]> = keys.iter().map(|k| k.verifying_key().to_bytes()).collect();
            let role = check_against_ledger(own_address, &publics, &core.replica.state, core.replica.height)?;
            println!("{role}");
            if let Ok(raw) = fs::read_to_string(&self.config_file) {
                if let Ok(declared) = toml::from_str::<EdetConfig>(&raw) {
                    for line in
                        unregistered_peers(&declared.consensus.p2p.persistent_peers, &core.replica.state, &genesis)
                    {
                        say!("{line}");
                    }
                }
            }
        }
        let ring = std::sync::Arc::new(KeyRing::new(own_address.0, keys, Some(self.next_key_file.clone())));
        // The key the ledger names for this validator at the height after the
        // opened head; every commit publishes the next (`Running::on_decided`).
        {
            let core = node.lock();
            let next = core.replica.height + 1;
            ring.publish(next, crate::engine_malachite::consensus_key_at(&core.replica, own_address, next));
        }
        // The HTTP layer signs answers with the same ring (`crate::attest`),
        // at the consensus height after the state it read: the set live now.
        let attest_ring = ring.clone();
        let _ = node
            .attestor
            .set(Box::new(move |height, digest| attest_ring.attest(height + 1, digest)));
        // And opens what a wallet seals to the key that signed (`serve::sealed`):
        // a submission travels sealed to this validator's consensus key.
        let open_ring = ring.clone();
        let _ = node.agreement.set(Box::new(move |to, epk| open_ring.agree(to, epk)));
        // A credential names the node it is for by a consensus key, and this
        // node takes it only if its ring holds that key
        // (`serve::viewer_auth_message_for`).
        let holds_ring = ring.clone();
        let _ = node.holds_key.set(Box::new(move |key| holds_ring.holds(key)));
        // A corridor view is attested under the key a rotation moved from as
        // well, while the ring holds it (`attest::PRIOR_HEADER`).
        let prior_ring = ring.clone();
        let _ = node
            .prior_attestor
            .set(Box::new(move |height, digest| prior_ring.attest_prior(height + 1, digest)));
        // The corridor service reads a partner's views as this validator
        // (`attest::ReadSigner`), with the key the ledger names at the height
        // after the head as it stands when the read is signed: the ring names
        // a key for that height only.
        let (read_ring, read_node) = (ring.clone(), node.clone());
        let _ = node.read_signer.set(Box::new(move |message| {
            let head = read_node.lock().head();
            read_ring.sign_read(head + 1, message)
        }));
        // Its posts to the other validators' `/p2p/*` are signed with the same
        // key, named at the height after the head as it stands when the post
        // is signed (`serve::p2p`); a block committed between the read of the
        // head and the signature has published the key for the height above,
        // none for that one, so the head is read once more.
        let (gossip_ring, gossip_node) = (ring.clone(), node.clone());
        let _ = node.gossip_signer.set(Box::new(move |digest| {
            (0..2).find_map(|_| {
                let head = gossip_node.lock().head();
                gossip_ring.attest(head + 1, digest)
            })
        }));
        if !node.targets().is_empty() {
            let head = node.lock().head();
            node.note_gossip_mode(ring.key_named(head + 1).is_some());
        }
        let faults = harness_faults();
        if faults != crate::serve::Faults::default() {
            say!("{faults:?}: this node answers its corridor partner bent (a harness override)");
            let _ = node.faults.set(faults);
        }
        let commit_ring = ring.clone();
        *self.ring.lock().unwrap_or_else(|e| e.into_inner()) = Some(ring);
        let halting_node = node.clone();
        crate::engine_halt::on_safety_failure(Box::new(move |reason| {
            halting_node.lock().replica.halt_for_consensus_log(reason.to_string());
        }));
        let diverged_node = node.clone();
        crate::engine_halt::on_divergence(Box::new(move |refused| {
            let mut core = diverged_node.lock();
            let height = refused.height.unwrap_or(core.replica.height + 1);
            core.replica.halt_for_divergence(height, refused.line.clone());
        }));

        // The transport identity is the primary consensus key, as it always
        // was (every configured peer names it, `split_by_dialer` orders by
        // it), and the validator proof is that key vouching for it.
        let keypair = self.get_keypair(private_key.clone());
        let signer = self.get_signing_provider(private_key.clone());
        let peer_id = keypair.public().to_peer_id().to_bytes();
        let proof = signer
            .sign_validator_proof(private_key.verifying_key().to_bytes().to_vec(), peer_id)
            .await
            .map_err(|e| eyre::eyre!("failed to sign this node's validator proof: {e}"))?;
        let proof_bytes = malachitebft_app_channel::app::types::codec::Codec::encode(&EdetCodec, &proof)
            .map_err(|e| eyre::eyre!("failed to encode this node's validator proof: {e}"))?;
        let identity =
            NetworkIdentity::new_validator(config.moniker.clone(), keypair, own_address.to_string(), proof_bytes);
        // Every peer the operator configured, dialed or not: a source of
        // proposals beside the ledger's validators (`engine_malachite::part_sources`).
        let configured_peers: Vec<malachitebft_app_channel::app::types::PeerId> = fs::read_to_string(&self.config_file)
            .ok()
            .and_then(|raw| toml::from_str::<EdetConfig>(&raw).ok())
            .map(|declared| {
                declared
                    .consensus
                    .p2p
                    .persistent_peers
                    .iter()
                    .filter_map(peer_id_in)
                    .filter_map(|id| malachitebft_app_channel::app::types::PeerId::from_bytes(&id.to_bytes()).ok())
                    .collect()
            })
            .unwrap_or_default();
        // Who this node expects at its consensus port, set before the first
        // connection can arrive; the loop keeps it current (`engine_halt`).
        crate::engine_halt::listed(
            crate::engine_malachite::part_sources(&node.lock().replica, &configured_peers)
                .iter()
                .map(ToString::to_string),
        );
        let (channels, engine_handle) = malachitebft_app_channel::start_engine(
            ctx,
            config,
            WalContext::new(self.home_dir.join("wal").join("consensus.wal"), EdetCodec),
            NetworkContext::new(identity, EdetCodec),
            ConsensusContext::new_validator(
                own_address,
                Box::new(EdetSigningProvider::new(private_key.clone(), genesis.chain_id.clone())),
                Box::new(signer),
            ),
            SyncContext::new(EdetCodec),
            RequestContext::new(100),
        )
        .await?;

        let tx_event = channels.events.clone();

        // The browser-client API, when this node serves one: client routes
        // plus tx gossip, and no block production of any kind — the only
        // writer into this core is the `Decided` handler below. Bound before
        // the engine loop starts so a UI that connects immediately is never
        // refused.
        if self.client.is_some() {
            crate::serve::spawn_client(node.clone(), self.client.clone().unwrap_or_default().limits)
                .await
                .map_err(|e| eyre::eyre!("failed to bind the client API on port {}: {e}", node.cfg.listen_port))?;
        }

        // The corridors this node's operator configured: the task that reads
        // each partner and submits what any node may (`crate::corridor`). It
        // runs on a node that serves no client API too, since it only reads
        // the partner's and submits to its own mempool; it is the partner
        // that needs ITS client API to read ours.
        if let Some(refused) = (!corridors.partners.is_empty())
            .then(|| corridors.faults())
            .filter(|f| !f.is_empty())
        {
            eyre::bail!("config.toml [corridors] cannot be run: {}", refused.join("; "));
        }
        crate::corridor::spawn(node.clone(), corridors);

        // Cluster harness: an externally-injected tx this node carries into
        // whichever height it next proposes. That harness runs its nodes with no
        // client API and so no tx gossip either (`ClientApi::peers` is what
        // carries a submission between mempools), so it seeds every node's
        // mempool with the SAME signed tx up front; `Mempool::push` dedups by
        // hash. Absent outside the loopback cluster harness. In the embedded
        // app, client submissions arrive live via `serve::submit`.
        // Held to the same authentication rule as any other ingress
        // (`serve::submit`, `Block::verify_txs`) even though the file is local
        // and trusted: this is the one path into the mempool that does not go
        // through `serve::submit`, and a mempool entry becomes a proposal. An
        // unauthenticated one would only ever produce blocks every peer votes
        // invalid — this node stalling itself, over and over.
        if let Ok(raw) = fs::read_to_string(self.home_dir.join("seed_tx.json")) {
            match serde_json::from_str::<SignedTx>(&raw) {
                Ok(tx) if tx.is_authenticated(&genesis.chain_id) => {
                    node.lock().mempool.push(tx);
                }
                Ok(_) => say!("ignoring seed_tx.json: its transaction is not properly signed"),
                Err(_) => say!("ignoring seed_tx.json: not a decodable transaction"),
            }
        }
        // Verification only (`verify_decided`): which key signs is the ring's,
        // to which each commit publishes the key the next height names.
        let signing = EdetSigningProvider::with_ring(private_key, genesis.chain_id.clone(), commit_ring);
        // Harness observability side channel (`just malachite-cluster` / the
        // cluster test): committed height + state hash after each commit,
        // never consulted by consensus itself.
        let status_path = self.home_dir.join("status.json");

        let engine_node = node.clone();
        let halt_at = self.halt_at;
        // **Harness-only**, like `EDET_EMPTY_BLOCK_MS`: shifts the one clock
        // consensus reads (`time_source`: a proposal's time and the screen's
        // plausibility bound), so a probe can run a validator ten minutes slow
        // (`tests/malachite_clock.rs`). Nothing else reads it.
        let skew = clock_skew_secs();
        if skew != 0 {
            say!("EDET_CLOCK_SKEW_SECS={skew}: this node's consensus clock is shifted (a harness override)");
        }
        // **Harness-only**, like the clock shift above: when this validator
        // proposes, it streams a second value for the same round beside the
        // one it proposes (`tests/malachite_equivocation.rs`).
        let conflicting_proposals = std::env::var_os("EDET_CONFLICTING_PROPOSALS").is_some();
        if conflicting_proposals {
            say!(
                "EDET_CONFLICTING_PROPOSALS: this validator streams a second, different value for every round it \
                 proposes in (a harness override)"
            );
        }
        // **Harness-only**, like the two above: this validator never reads a
        // polka off its vote keeper, as when the read times out, so it judges
        // every value it does not hold by its age (`tests/malachite_adopt.rs`).
        let polka_unread = std::env::var_os("EDET_POLKA_UNREAD").is_some();
        if polka_unread {
            say!(
                "EDET_POLKA_UNREAD: this validator reads no polka off its vote keeper, and judges every value it \
                 does not hold by its age (a harness override)"
            );
        }
        // **Harness-only**, like the three above: a validator that proposes
        // its batch as a build without the proposer's dry run does
        // (`tests/malachite_poison.rs`).
        let propose_unchecked = std::env::var_os("EDET_PROPOSE_UNCHECKED").is_some();
        if propose_unchecked {
            say!(
                "EDET_PROPOSE_UNCHECKED: this validator proposes its batch without a dry run, and leaves nothing \
                 out of a block (a harness override)"
            );
        }
        let app_handle: JoinHandle<Result<(), String>> = tokio::spawn(async move {
            let time_source = move || {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0)
                    .saturating_add_signed(skew)
            };
            crate::engine_malachite::run(
                engine_node,
                channels,
                time_source,
                own_address,
                signing,
                Some(status_path),
                configured_peers,
                halt_at,
                conflicting_proposals,
                polka_unread,
                propose_unchecked,
            )
            .await
            .map_err(|e| {
                let e = e.to_string();
                say!("edet consensus loop exited: {e}");
                e
            })
        });

        Ok(EdetNodeHandle { app: app_handle, engine: engine_handle, tx_event, node })
    }

    pub async fn run(self) -> eyre::Result<()> {
        let handle = self.start().await?;
        let node = handle.node.clone();
        let joined = match handle.app.await {
            Err(e) if e.is_panic() => Ok(Err(halt_on_a_panic(&node, e.into_panic().as_ref()))),
            other => other,
        };
        consensus_outcome(joined)
    }
}

/// **A consensus loop that panicked is this node's halt**: the replica stops
/// (every read 503), `HALT:` is printed with what the panic said, and the
/// process exits non-zero. A panic while applying a certified block is
/// caught where it happens (`engine_malachite::commit_certified`); this is
/// every other one, which left a lost task and a node serving reads with no
/// line saying why it had stopped.
fn halt_on_a_panic(node: &crate::serve::Node, payload: &(dyn std::any::Any + Send)) -> String {
    let why = halted_by_a_panic(&mut node.lock().replica, payload);
    say!(
        "HALT: {why}. This node commits nothing further, answers every read with 503 and exits; the WAL and the \
         snapshot hold what reached the disk, and a restart replays the consensus log from there."
    );
    why
}

/// The replica's half of `halt_on_a_panic`: halted at the height it was
/// deciding, with what the panic said.
pub(super) fn halted_by_a_panic(replica: &mut crate::replica::Replica, payload: &(dyn std::any::Any + Send)) -> String {
    let why = format!("the consensus loop panicked ({})", crate::engine_malachite::panic_message(payload));
    let height = replica.height + 1;
    replica.halt_for_panic(height, why.clone());
    why
}

/// The environment a harness sets to bend what a validator does: the clock
/// consensus reads, the snapshot interval and the prune margin (past the
/// 256-block floor `--prune-margin-blocks` holds), the empty-block pace, how it
/// answers a corridor partner (`serve::Faults`: a lying body, a lagging
/// attestation), whether it casts any precommit for a value
/// (`EDET_WITHHOLD_PRECOMMITS`), whether each proposal it makes is followed
/// by a second, different value streamed for the same round
/// (`EDET_CONFLICTING_PROPOSALS`), whether it reads its vote keeper for a
/// polka at all (`EDET_POLKA_UNREAD`), how often it trims its malloc
/// arenas (`EDET_MALLOC_TRIM_MS`, `spawn_malloc_trim`), a sale of an amount
/// that breaks conservation when it is applied (`EDET_POISON_SALE`, in minor
/// units, `replica::arm_poison_sale`), and whether it proposes its batch without
/// a dry run (`EDET_PROPOSE_UNCHECKED`, a validator on a build without the
/// rule).
pub(super) const HARNESS_OVERRIDES: [&str; 12] = [
    "EDET_CLOCK_SKEW_SECS",
    "EDET_SNAPSHOT_INTERVAL",
    "EDET_PRUNE_MARGIN_BLOCKS",
    "EDET_EMPTY_BLOCK_MS",
    "EDET_CORRIDOR_LIE",
    "EDET_ATTEST_LAG_BLOCKS",
    "EDET_WITHHOLD_PRECOMMITS",
    "EDET_CONFLICTING_PROPOSALS",
    "EDET_POLKA_UNREAD",
    "EDET_MALLOC_TRIM_MS",
    "EDET_POISON_SALE",
    "EDET_PROPOSE_UNCHECKED",
];

/// The harness-only corridor faults (`serve::Faults`): `EDET_CORRIDOR_LIE`
/// set at all, and `EDET_ATTEST_LAG_BLOCKS` as a number of blocks (zero when
/// unset or unreadable). Honoured only where `refuse_harness_overrides` let
/// the node boot.
fn harness_faults() -> crate::serve::Faults {
    crate::serve::Faults {
        corridor_lie: std::env::var_os("EDET_CORRIDOR_LIE").is_some(),
        attest_lag_blocks: env_u64("EDET_ATTEST_LAG_BLOCKS").unwrap_or(0),
    }
}

/// **A harness override is refused at boot unless this is a debug build or the
/// dev chain**, with a line naming it. The release binary honoured each of
/// them on any chain, so a variable left in a validator's environment moved
/// its clock, its pace or how much history it kept, with nothing in its
/// configuration to say so. Every harness runs the debug binary on the dev
/// chain, and both conditions are asked so either suffices.
pub(super) fn refuse_harness_overrides(
    chain_id: &str,
    debug_build: bool,
    var: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> eyre::Result<()> {
    if debug_build || chain_id == crate::block::DEV_CHAIN_ID {
        return Ok(());
    }
    let set: Vec<&str> = HARNESS_OVERRIDES.into_iter().filter(|name| var(name).is_some()).collect();
    if set.is_empty() {
        return Ok(());
    }
    eyre::bail!(
        "refusing to start: {} is set in this validator's environment. Each is a harness override, honoured only \
         by a debug build or on the dev chain \"{}\"; this is a release build on chain \"{chain_id}\". Unset it \
         (an operator sets the prune margin with --prune-margin-blocks)",
        set.join(", "),
        crate::block::DEV_CHAIN_ID
    )
}

/// The harness-only clock shift, `EDET_CLOCK_SKEW_SECS` (seconds, signed);
/// zero when unset or unreadable.
fn clock_skew_secs() -> i64 {
    std::env::var("EDET_CLOCK_SKEW_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

/// **A consensus port this node cannot bind is refused at boot.** Upstream's
/// transport task logs a failed listen and returns, and the actors above it
/// run on with no transport: a validator that looks alive, commits nothing
/// and hears nobody, which a leaked process or a second node on one home
/// produces. Binding once here and letting go costs nothing and makes it a
/// refusal that names the address.
fn refuse_an_unbindable_listen_address(addr: &Multiaddr) -> eyre::Result<()> {
    use multiaddr::Protocol;
    let mut ip = None;
    let mut port = None;
    for p in addr.iter() {
        match p {
            Protocol::Ip4(a) => ip = Some(std::net::IpAddr::V4(a)),
            Protocol::Ip6(a) => ip = Some(std::net::IpAddr::V6(a)),
            Protocol::Tcp(p) => port = Some(p),
            _ => {}
        }
    }
    let (Some(ip), Some(port)) = (ip, port) else { return Ok(()) };
    std::net::TcpListener::bind((ip, port)).map(drop).map_err(|e| {
        eyre::eyre!("the consensus listen address {addr} cannot be bound ({e}): is another node running on it?")
    })
}

/// The TCP port a multiaddr names, if it names one.
fn tcp_port_of(addr: &Multiaddr) -> Option<u16> {
    addr.iter().find_map(|p| match p {
        multiaddr::Protocol::Tcp(port) => Some(port),
        _ => None,
    })
}

/// Descriptors a node keeps beside its client places and its consensus
/// transport's: the store's logs and snapshots, the engine's own log, the
/// gossip and corridor clients, the metrics page.
pub(super) const DESCRIPTOR_RESERVE: u64 = 256;

/// **What a node may hold at once, in descriptors**: its client places
/// (`ListenerLimits::max_connections`), the consensus transport's four limits
/// (upstream's `connection_limits`: four times `num_inbound_peers` pending and
/// as many established inbound, four times `num_outbound_peers` each way out;
/// a repin re-reads it), and `DESCRIPTOR_RESERVE`.
pub(super) fn descriptors_needed(client: Option<&ClientApi>, discovery: &DiscoveryConfig) -> u64 {
    let client = client.map_or(0, |c| c.limits.max_connections as u64);
    let consensus = 8 * (discovery.num_inbound_peers as u64 + discovery.num_outbound_peers as u64);
    client + consensus + DESCRIPTOR_RESERVE
}

/// **The descriptor limit a node runs under**, from the soft and hard limits
/// it was started with: none to set where the soft one covers `needed`; the
/// hard one, or `needed` below it, where it does not; and a refusal where even
/// the hard one cannot, naming the unit's `LimitNOFILE`.
pub(super) fn descriptor_plan(soft: u64, hard: u64, needed: u64) -> Result<Option<u64>, String> {
    if soft >= needed {
        return Ok(None);
    }
    if hard < needed {
        return Err(format!(
            "this node may hold {needed} descriptors at once (its client places, the consensus transport's and \
             {DESCRIPTOR_RESERVE} beside) and its hard limit is {hard}: raise it (LimitNOFILE=65536 in the service's \
             unit, doc/runbook.md section 2) or lower --client-max-connections"
        ));
    }
    Ok(Some(hard.min(needed.max(soft).saturating_mul(4)).max(needed)))
}

/// Raise this process's soft descriptor limit as `descriptor_plan` says, and
/// say so; refuse the boot where it cannot be. Off Unix there is no such
/// limit to read.
#[cfg(not(unix))]
fn raise_descriptor_limit(_needed: u64) -> eyre::Result<()> {
    Ok(())
}

/// Raise this process's soft descriptor limit as `descriptor_plan` says, and
/// say so; refuse the boot where it cannot be.
#[cfg(unix)]
fn raise_descriptor_limit(needed: u64) -> eyre::Result<()> {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: getrlimit writes the struct it is handed and nothing else.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        eyre::bail!("the descriptor limit cannot be read: {}", std::io::Error::last_os_error());
    }
    // `rlim_t` is a `u64` here and narrower on some 32-bit Unix.
    #[allow(clippy::useless_conversion)]
    let (soft, hard) = (u64::from(limit.rlim_cur), u64::from(limit.rlim_max));
    let Some(raised) = descriptor_plan(soft, hard, needed).map_err(|e| eyre::eyre!(e))? else {
        return Ok(());
    };
    limit.rlim_cur = libc::rlim_t::try_from(raised).unwrap_or(limit.rlim_max);
    // SAFETY: setrlimit reads the struct it is handed; a soft limit at or under
    // the hard one needs no privilege.
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } != 0 {
        eyre::bail!(
            "the descriptor limit cannot be raised from {soft} to {raised}: {}",
            std::io::Error::last_os_error()
        );
    }
    println!("descriptor limit raised from {soft} to {raised}: this node may hold {needed} at once");
    Ok(())
}

/// **What the consensus loop's end means for the process.**
///
/// A validator that halted on a violated invariant has stopped on purpose, and
/// its exit status is how a supervisor learns that: printed inside the loop's
/// own task and dropped there, a halt exits 0, which `systemd` and every
/// orchestrator read as a clean shutdown — no restart policy, no alert, a
/// validator missing from the set with a log nobody was told to read. So an
/// `Err` from the loop, or a loop that panicked, is an `Err` here, and `main`
/// returns it (exit status 1).
pub(super) fn consensus_outcome(joined: Result<Result<(), String>, tokio::task::JoinError>) -> eyre::Result<()> {
    match joined {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(eyre::eyre!("the consensus loop stopped: {e}")),
        Err(e) => Err(eyre::eyre!("the consensus loop did not finish: {e}")),
    }
}
