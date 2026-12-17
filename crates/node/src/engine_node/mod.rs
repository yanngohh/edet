//! The edet node binding and a loopback testnet-config generator
//! (`--features malachite`): the bootstrap `start_engine` needs, wired to the
//! `EdetContext` (`engine_context.rs`), the wire codec (`engine_codec.rs`) and
//! the application-channel handler loop (`engine_malachite::run`).
//!
//! Modeled on upstream's channel example app: an `EdetApp` playing the role
//! of that example's node, keeping its home layout
//! (`<home>/config/{config.toml, genesis.json, priv_validator_key.json}`),
//! but writing those files itself (`write_node_home`) rather than through
//! `malachitebft-test-cli` — the read side never used that crate anyway, and
//! its presence in the graph made the desktop client unbuildable; see
//! `write_node_home`'s own doc comment.
//!
//! One deliberate departure from the vendored example: `TestContext`'s
//! `Address::from_public_key` derives a validator's address FROM its public
//! key. `EdetAddress` is a stable `MemberId` instead (`engine_context.rs`'s
//! own doc comment: never key-derived, since edet members rotate keys) — so
//! a node's address is the member its home declares, or the genesis entry its
//! key founded, confirmed against the replayed ledger at boot
//! (`resolve_member`, `check_against_ledger`), and genesis
//! validators are edet's own dev founders (`block::dev_secret`/`pubkey_of`,
//! the same BIP39 derivation every other dev harness in this crate uses),
//! not Malachite's generic `CanGeneratePrivateKey`/`CanMakeGenesis` machinery
//! (which mints validator keys with no connection to edet identity at all).
//! `write_testnet` below is this file's own stand-in for the vendored
//! `testnet`/`init` commands, hand-rolled for exactly that reason.
//!
//! Status: run, not merely compiled. A single loopback validator commits;
//! `tests/malachite_cluster.rs` runs a real 4-validator genesis as separate OS
//! processes gossiping over loopback TCP (3 live, 1 down) and asserts they
//! commit a signed transaction and agree on the state hash; and with
//! `ClientApi` set, `tests/malachite_http.rs` drives the whole thing from a
//! browser-shaped HTTP client. Still single-host loopback with dev-key
//! genesis — not a geo-distributed deployment, and not audited.

use malachitebft_app_channel::app::config::{
    ConsensusConfig, DiscoveryConfig, LoggingConfig, MetricsConfig, NodeConfig, P2pConfig, PubSubMaxSizePerTopic,
    RuntimeConfig, TransportProtocol, ValuePayload, ValueSyncConfig,
};
use multiaddr::Multiaddr;
use serde::{Deserialize, Serialize};

mod app;
mod genesis;
mod home;
mod identity;
mod init;
mod metrics;
mod peers;
#[cfg(test)]
mod tests;

pub use app::{ClientApi, EdetApp, EdetNodeHandle};
#[cfg(any(test, feature = "serve"))]
pub use genesis::dev_seed_members;
pub(crate) use genesis::root_salt_of;
pub use genesis::{
    check_blocking_power, check_founding_validators_seed, check_genesis_proof, check_seed_total, check_validator_floor,
    empty_roll_warning, founding_roll, genesis_state, genesis_state_for, genesis_warnings, is_dev_chain, is_dev_key,
    parse_proof_hex, seed_concentration_warning, EdetGenesis, EdetGenesisEntry, EdetGenesisSeedMember,
    EdetPrivateKeyFile, EdetRecovery, EdetRecoveryAssent, GENESIS_KEYS,
};
#[cfg(unix)]
pub use home::refuse_permissive_key_file;
pub use home::{check_protocol_stamp, read_protocol_stamp, write_protocol_stamp};
pub use identity::{check_against_ledger, drop_staged_claimed_elsewhere, resolve_member};
pub use init::{
    add_peer, init_home, keygen, keygen_proving, parse_member_address, prove_key_file, write_seed_tx, write_solo_home,
    write_solo_home_on, write_testnet, SOLO_CONSENSUS_PORT,
};
pub use metrics::{metrics_listener, parse_metrics_port};
pub use peers::{peer_id_of_public, peer_id_of_secret, unregistered_peers};

// ---------------------------------------------------------------------------
// Config (mirrors the vendored channel example's `Config` byte-for-byte)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EdetConfig {
    pub moniker: String,
    /// **The member this node validates for.** `init` writes it: from the
    /// genesis for a founding validator, from `--member` for one the ledger
    /// seats later, whose key no genesis names. A home without it (written
    /// before the field existed) is resolved against the genesis as it always
    /// was. The ledger CONFIRMS it at boot rather than supplying it, because a
    /// fresh home has not replayed the block that registered its key yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<u64>,
    pub logging: LoggingConfig,
    pub consensus: ConsensusConfig,
    pub value_sync: ValueSyncConfig,
    pub metrics: MetricsConfig,
    pub runtime: RuntimeConfig,
    /// **The corridors this node watches** (`[corridors]`, `crate::corridor`):
    /// for each partner chain, the client URLs of its validators' nodes, which
    /// are the operator's and nothing a partner serves ever adds to. Absent
    /// from a written file when nothing is configured.
    #[serde(default, skip_serializing_if = "crate::corridor::CorridorsConfig::is_empty")]
    pub corridors: crate::corridor::CorridorsConfig,
}

impl NodeConfig for EdetConfig {
    fn moniker(&self) -> &str {
        &self.moniker
    }
    fn consensus(&self) -> &ConsensusConfig {
        &self.consensus
    }
    fn consensus_mut(&mut self) -> &mut ConsensusConfig {
        &mut self.consensus
    }
    fn value_sync(&self) -> &ValueSyncConfig {
        &self.value_sync
    }
    fn value_sync_mut(&mut self) -> &mut ValueSyncConfig {
        &mut self.value_sync
    }
}

/// Loopback consensus ports for a locally generated testnet — distinct from
/// the vendored example's `27000`/`29000` bases so the two never collide if
/// ever run side by side on the same machine.
///
/// It is deliberately not `27500`, which is **passim**'s port — the Local
/// Caching Server that ships enabled on Fedora and starts on demand. The
/// collision is not a flake and not "another node left running": on such a
/// machine node 0 of every generated testnet silently fails to bind, the
/// cluster never reaches quorum, and `malachite_cluster`,
/// `malachite_byzantine`, `malachite_http`'s 2-validator case and `just e2e`
/// all fail together at their liveness timeouts, reading exactly like a
/// consensus fault. Observed on Fedora 44, mid-session, when passim happened
/// to start.
///
/// Any fixed port can be taken by something, so the base is also
/// overridable: set `EDET_CONSENSUS_BASE_PORT` (and `EDET_METRICS_BASE_PORT`)
/// before generating a testnet. The value is baked into the generated
/// `config.toml`, so it must be set for `malachite testnet`, not merely for
/// the run — which is the honest shape, since the peer addresses of the other
/// nodes are written into that file too.
fn base_port(var: &str, default: usize) -> usize {
    std::env::var(var).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn consensus_base_port() -> usize {
    base_port("EDET_CONSENSUS_BASE_PORT", 26600)
}

/// A harness override read from the environment, or `None`.
fn env_u64(name: &str) -> Option<u64> {
    std::env::var(name).ok().and_then(|v| v.parse().ok())
}

fn metrics_base_port() -> usize {
    base_port("EDET_METRICS_BASE_PORT", 29500)
}

/// **The genesis file goes to the operators alone**: what `genesis init` and
/// `genesis recover` print beside the fingerprint. The file carries the
/// state-root salt (`EdetGenesis::root_salt`), which is what keeps the sibling
/// hashes of an inclusion proof from being brute-forced to the records beside
/// the one proved; the hash and the fingerprint are what every operator and
/// every member compares, and they are public.
pub const GENESIS_FILE_PRIVATE: &str = "hand the genesis file to the operators alone, privately, and keep it \
     encrypted offline: it carries the state-root salt, which keeps the records beside a proved one from being read \
     off its proof. Publish only its sha256sum and the fingerprint.";

/// **The step every ceremony command ends on, sealed chain or open**
/// (`genesis init`, `genesis recover`, `malachite init`, `doc/runbook.md`
/// section 1): the consensus port belongs to the validator set. A peer that
/// connects and never identifies itself is not refused, holds a place the
/// validators need, and cannot be closed by the node.
pub const CONSENSUS_PORT_STEP: &str = "FIREWALL the consensus port to the validator set alone, whether the chain \
     is sealed or open: a peer that connects and never identifies itself is not refused, holds a place the \
     validators need, and this node cannot close it. A firewall or a private network, extended with every \
     add-peer (doc/runbook.md, section 1).";

/// **The shape of every node config this tree writes**, whatever wrote it: no
/// discovery (a fixed set names its peers directly, and a discovered address
/// may be a name — see `resolve_peer_names`), metrics off (kept out of the
/// boot proof's surface), value payload `ProposalAndParts` (this crate's
/// `GetValue`/`ReceivedProposalPart` handlers always stream and reassemble
/// chunked parts, so the parts stream must actually travel the wire), and a
/// single-threaded runtime.
///
/// One function, because there are two callers and they must not drift: a
/// loopback testnet and a real federation differ in their addresses and in
/// nothing else. A federation home written by hand — which is what an
/// operator had to do before `init` existed — is exactly where a difference
/// would appear and go unnoticed until the mesh failed to form.
fn node_config(
    moniker: String,
    listen_addr: Multiaddr,
    persistent_peers: Vec<Multiaddr>,
    metrics_port: usize,
) -> EdetConfig {
    EdetConfig {
        moniker,
        member: None,
        logging: LoggingConfig::default(),
        consensus: ConsensusConfig {
            value_payload: ValuePayload::ProposalAndParts,
            p2p: P2pConfig {
                listen_addr,
                persistent_peers,
                discovery: DiscoveryConfig { enabled: false, ..Default::default() },
                // **Every topic carries up to the global gossip cap**
                // (`pubsub_max_size`, 4 MiB). The consensus topic carries the
                // signed `Proposal`, which embeds the whole block as JSON, up
                // to 2 MiB at `block::MAX_BLOCK_BYTES`; a part (a 64 KiB
                // chunk, a quarter of a MiB as JSON) would fit a lower cap on
                // its topic, but a peer spends the consensus topic's instead,
                // so a cap on parts alone bounds nothing anyone can send
                // (`a_worst_case_block_fits_every_cap_the_engine_carries_it_under`
                // reads each topic's cap off this config).
                pubsub_max_size_per_topic: PubSubMaxSizePerTopic::default(),
                ..Default::default()
            },
            ..Default::default()
        },
        value_sync: ValueSyncConfig::default(),
        metrics: MetricsConfig { enabled: false, listen_addr: format!("127.0.0.1:{metrics_port}").parse().unwrap() },
        runtime: RuntimeConfig::SingleThreaded,
        corridors: Default::default(),
    }
}

/// One node's config out of `total` in a loopback testnet: TCP listen
/// address `127.0.0.1:{consensus base + index}`, explicit persistent
/// peers at every other index's address.
fn make_config(index: usize, total: usize) -> EdetConfig {
    let consensus_base = consensus_base_port();
    let mut config = node_config(
        format!("edet-{index}"),
        TransportProtocol::Tcp.multiaddr("127.0.0.1", consensus_base + index),
        (0..total)
            .filter(|&j| j != index)
            .map(|j| {
                TransportProtocol::Tcp
                    .multiaddr("127.0.0.1", consensus_base + j)
                    .with_p2p(peer_id_of_secret(&crate::block::dev_consensus_secret(j as u8)))
                    .expect("a fresh address carries no peer id yet")
            })
            .collect(),
        metrics_base_port() + index,
    );
    config.member = Some(index as u64);
    config
}

/// The largest message the transport of every home this tree writes carries
/// on each gossip topic a block travels on, and the largest sync answer, in
/// bytes (`node_config`): what a block's JSON forms must fit
/// (`block::MAX_BLOCK_BYTES`). A topic with no cap of its own carries the
/// global one.
#[cfg(test)]
pub(crate) struct TransportCaps {
    /// The topic the signed `Proposal`, with the block inside, travels on.
    pub consensus: usize,
    /// The topic a proposal's parts travel on.
    pub proposal_parts: usize,
    /// A sync answer.
    pub answer: usize,
}

#[cfg(test)]
pub(crate) fn transport_caps() -> TransportCaps {
    let p2p = node_config("caps".into(), TransportProtocol::Tcp.multiaddr("127.0.0.1", 1), Vec::new(), 2)
        .consensus
        .p2p;
    let global = p2p.pubsub_max_size.as_u64() as usize;
    let topic = |cap: Option<u64>| cap.map_or(global, |c| (c as usize).min(global));
    let per_topic = p2p.pubsub_max_size_per_topic;
    TransportCaps {
        consensus: topic(per_topic.consensus.map(|c| c.as_u64())),
        proposal_parts: topic(per_topic.proposal_parts.map(|c| c.as_u64())),
        answer: p2p.rpc_max_size.as_u64() as usize,
    }
}
