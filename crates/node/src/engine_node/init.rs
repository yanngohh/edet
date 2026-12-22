//! The founding ceremony's node side: key generation, home initialisation, and the loopback
//! testnet and solo homes.

use std::fs;
use std::path::Path;

use malachitebft_app_channel::app::config::TransportProtocol;
use multiaddr::{Multiaddr, PeerId};

use edet_state::state::DEV_ROOT_SALT;
use edet_state::State;

use crate::block::SignedTx;
use crate::engine_context::EdetAddress;

use super::genesis::{
    dev_seed_members, genesis_state, genesis_warnings, EdetGenesis, EdetGenesisEntry, EdetPrivateKeyFile,
};
use super::home::{node_home, refuse_permissive_key_file, write_node_home, write_private_key};
use super::identity::resolve_member;
use super::peers::{
    is_name, peer_id_in, peer_id_of_public, peer_id_of_secret, refuse_an_entry_that_names_no_host, split_by_dialer,
};
use super::{make_config, node_config, EdetConfig};

// ---------------------------------------------------------------------------
// The founding ceremony's node side: keygen, then init
// ---------------------------------------------------------------------------

/// **Mint a consensus key file and return its public half**, which is what the
/// operator hands the genesis author.
///
/// The private half never leaves this function or the file, and the file is
/// created 0600 by `write_private_key` — the mode set before the bytes land,
/// because "briefly world-readable" is the same security property as
/// world-readable.
///
/// Refuses to overwrite. A key file that already exists is a validator's
/// identity in the genesis of some chain, and silently replacing it makes that
/// node's certificates unverifiable against a validator set it can no longer
/// sign for. The operator moves the old file themselves, which is the moment
/// to notice.
pub fn keygen(path: &Path) -> eyre::Result<[u8; 32]> {
    mint_key(path).map(|secret| crate::block::pubkey_of(&secret))
}

/// **A fresh consensus key and the proof its registration carries**: the
/// public half, and the key's own signature over this ledger's chain id and
/// the address of the member that will register it
/// (`edet_state::possession`). `Tx::SetConsensusKey` is checked against it, so
/// a key published before it is registered cannot be registered by anybody
/// else. The proof is for ONE member on ONE chain: a registration for another
/// needs another.
pub fn keygen_proving(path: &Path, chain_id: &str, member: &[u8; 20]) -> eyre::Result<([u8; 32], [u8; 64])> {
    let secret = mint_key(path)?;
    let proof = edet_state::possession::prove_consensus_key(&secret, chain_id, member);
    Ok((crate::block::pubkey_of(&secret), proof))
}

/// **The proof of possession of a consensus key already minted**, for the
/// member at `address` on `chain_id`, and the key's public half: what an
/// operator whose key was asked for before its chain id was fixed hands the
/// genesis author (`malachite prove`). The file is read as `init` reads it,
/// refused where others may read it.
pub fn prove_key_file(path: &Path, chain_id: &str, address: &[u8; 20]) -> eyre::Result<([u8; 32], [u8; 64])> {
    refuse_permissive_key_file(path)?;
    let key: EdetPrivateKeyFile = serde_json::from_str(&fs::read_to_string(path)?)
        .map_err(|e| eyre::eyre!("{} is not a consensus key file: {e}", path.display()))?;
    let proof = edet_state::possession::prove_consensus_key(&key.secret, chain_id, address);
    Ok((crate::block::pubkey_of(&key.secret), proof))
}

/// A member's address as the wallet shows it: 40 hex digits, with or without
/// the `0x` in front.
pub fn parse_member_address(s: &str) -> Option<[u8; 20]> {
    let digits = s.strip_prefix("0x").unwrap_or(s);
    if digits.len() != 40 || !digits.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 20];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&digits[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// Draw a secret, write it at `path` (0600, refusing to overwrite) and return
/// it.
fn mint_key(path: &Path) -> eyre::Result<[u8; 32]> {
    if path.exists() {
        return Err(eyre::eyre!(
            "{} already exists. A consensus key file is a validator's identity in some chain's genesis, and \
             overwriting one makes every certificate it signed unverifiable — move it aside first if you really \
             mean to replace it.",
            path.display()
        ));
    }
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            fs::create_dir_all(dir)?;
        }
    }
    let mut secret = [0u8; 32];
    getrandom::getrandom(&mut secret)
        .map_err(|e| eyre::eyre!("could not draw a consensus key from the OS RNG: {e}"))?;
    write_private_key(path, secret)?;
    Ok(secret)
}

/// **Write a node home from a real genesis, this operator's own key and real
/// addresses** — the step between `genesis init` and running a validator, and
/// the one an operator used to have to do by hand.
///
/// Every check here is one the node would otherwise make at first boot, moved
/// to where the message can name what to fix:
///
///   - a **dev chain id** without `--dev`, mirroring `genesis init`. The dev
///     concessions (the published root salt, the dev-key tripwire) key on the
///     chain id, so a home written against a harness genesis is a home that
///     will run on published keys;
///   - a **key the genesis does not name, with no `--member`**. A founding
///     validator's member id is read off the genesis entry its key founded;
///     a validator the ledger seats after genesis holds a key no genesis
///     names and says which member it is (`resolve_member`), which the ledger
///     confirms at boot (`check_against_ledger`). Without either, the public
///     half printed by `keygen` never reached the ceremony;
///   - the **member key on the host**, which boot also refuses — a
///     validator signs with its consensus key, and a member key on a server is
///     an economic identity on a server;
///   - a **name in the listen address**, which is an interface to bind and so
///     always a literal;
///   - a **peer without a peer id, or with one the genesis does not carry**.
///     A pair of validators keeps one connection and which side dials it is
///     read off the two ids (`split_by_dialer`), so every entry ends in the
///     `/p2p/<peer id>` `keygen` printed for that validator; an id no
///     validator derives to is a dial the handshake refuses for ever, quietly.
///
/// `--peers` may be names: `resolve_peer_names` reads them once at boot.
#[allow(clippy::too_many_arguments)]
pub fn init_home(
    home_dir: &Path,
    genesis_file: &Path,
    key_file: &Path,
    listen: &str,
    peers: &[String],
    moniker: Option<&str>,
    metrics_port: usize,
    dev: bool,
    member: Option<u64>,
) -> eyre::Result<State> {
    if metrics_port == 0 || metrics_port > usize::from(u16::MAX) {
        return Err(eyre::eyre!("--metrics-port {metrics_port}: a TCP port from 1 to 65535"));
    }
    let raw = fs::read_to_string(genesis_file)?;
    let genesis: EdetGenesis =
        serde_json::from_str(&raw).map_err(|e| eyre::eyre!("{} is not a genesis file: {e}", genesis_file.display()))?;
    for said in genesis_warnings(&raw, &genesis) {
        say!("{said}");
    }
    if genesis.chain_id.starts_with(crate::block::DEV_CHAIN_ID) && !dev {
        return Err(eyre::eyre!(
            "genesis chain-id \"{}\" is a harness chain: it boots on edet's own published keys and published \
             state-root salt, which secure nothing. Pass --dev if that is really what you want.",
            genesis.chain_id
        ));
    }

    refuse_permissive_key_file(key_file)?;
    let key: EdetPrivateKeyFile = serde_json::from_str(&fs::read_to_string(key_file)?)
        .map_err(|e| eyre::eyre!("{} is not a consensus key file: {e}", key_file.display()))?;
    let public = crate::block::pubkey_of(&key.secret);
    if genesis.validators.iter().any(|v| v.public_key == public) {
        return Err(eyre::eyre!(
            "{} holds a MEMBER key: the genesis names it as a founder's economic identity, not as a validator's \
             signing key. A validator signs with its consensus key; `keygen` mints one.",
            key_file.display()
        ));
    }
    if member.is_none() && !genesis.validators.iter().any(|v| v.consensus_key == Some(public)) {
        return Err(eyre::eyre!(
            "the consensus key in {} is not one this genesis names (public half {}). The hex `keygen` printed has \
             to reach the genesis author as the CONSENSUSKEYHEX field of this operator's --validator entry — or, \
             for a validator the ledger seats after genesis, pass --member ID",
            key_file.display(),
            crate::block::hex32(&public)
        ));
    }
    let member = resolve_member(member, &[public], &genesis)?;
    // **The ceremony's cross-check**: the genesis is loaded as a start loads
    // it, every proof it carries checked; a real chain's founding entry with
    // a key and no proof is said, not refused, since a genesis written before
    // the proofs were asked stays joinable.
    let state = genesis_state(&genesis).map_err(|e| eyre::eyre!("{} does not load: {e}", genesis_file.display()))?;
    if !dev && genesis.recovery.is_none() {
        let unproved: Vec<String> = genesis
            .validators
            .iter()
            .filter(|v| v.consensus_key.is_some() && v.consensus_proof.is_none())
            .map(|v| v.address.0.to_string())
            .collect();
        if !unproved.is_empty() {
            say!(
                "warning: this genesis names consensus keys with no proof of possession (entries {}): nothing shows \
                 their holders gave them for those members on this chain. `genesis init` asks for one on a real \
                 chain; ask the genesis author for the file it wrote.",
                unproved.join(", ")
            );
        }
    }

    let listen_addr: Multiaddr = listen
        .parse()
        .map_err(|e| eyre::eyre!("--listen {listen} is not a multiaddr: {e}"))?;
    if listen_addr.iter().any(|p| is_name(&p)) {
        return Err(eyre::eyre!(
            "--listen {listen} carries a DNS name: a listen address is the interface to bind, which is always a \
             literal. Peers may be named; this may not."
        ));
    }
    let persistent_peers: Vec<Multiaddr> = peers
        .iter()
        .map(|p| {
            p.parse::<Multiaddr>()
                .map_err(|e| eyre::eyre!("--peers entry {p} is not a multiaddr: {e}"))
        })
        .collect::<eyre::Result<_>>()?;
    let own = peer_id_of_secret(&key.secret);
    split_by_dialer(&own, &persistent_peers)?;
    for peer in &persistent_peers {
        refuse_an_entry_that_names_no_host(peer)?;
    }
    let known: Vec<(EdetAddress, PeerId)> = genesis
        .validators
        .iter()
        .filter_map(|v| v.consensus_key.map(|k| (v.address, k)))
        .map(|(a, k)| peer_id_of_public(&k).map(|id| (a, id)))
        .collect::<eyre::Result<_>>()?;
    for peer in &persistent_peers {
        let id = peer_id_in(peer).expect("split_by_dialer refused every entry without an id");
        if !known.iter().any(|(_, k)| *k == id) {
            let table: Vec<String> = known.iter().map(|(a, k)| format!("{} is {k}", a.0)).collect();
            return Err(eyre::eyre!(
                "--peers entry {peer} names peer id {id}, which is no genesis validator's. A peer id is derived \
                 from the consensus key the ceremony recorded; by address, they are: {}. A validator the ledger \
                 seated after genesis is added with `malachite add-peer`",
                table.join("; ")
            ));
        }
    }

    let moniker = moniker.map(str::to_string).unwrap_or_else(|| format!("edet-{}", member.0));
    let mut config = node_config(moniker, listen_addr, persistent_peers, metrics_port);
    config.member = Some(member.0);
    write_node_home(home_dir, &config, &genesis, key.secret)?;
    Ok(state)
}

/// **Add a peer to a written home** — how the validators already running learn
/// a validator the ledger seated after genesis, whose peer id no genesis
/// carries and so no `init` could have written.
///
/// The entry ends in the `/p2p/<peer id>` `keygen` printed, like every entry:
/// which side of a pair dials is read off the two ids (`split_by_dialer`), so
/// the lower id dials and the other only needs the entry to recognise it. It
/// is not checked against the ledger here — the node reads it at its next
/// start and says which entries no registered consensus key derives to
/// (`unregistered_peers`). Refuses a duplicate id and this node's own.
pub fn add_peer(home_dir: &Path, peer: &str) -> eyre::Result<()> {
    let paths = node_home(home_dir);
    let mut config: EdetConfig = toml::from_str(&fs::read_to_string(&paths.config)?)
        .map_err(|e| eyre::eyre!("{} is not a node config: {e}", paths.config.display()))?;
    let addr: Multiaddr = peer.parse().map_err(|e| eyre::eyre!("{peer} is not a multiaddr: {e}"))?;
    let Some(id) = peer_id_in(&addr) else {
        return Err(eyre::eyre!(
            "{peer} carries no /p2p/<peer id>: every entry names the id `keygen` printed for that validator"
        ));
    };
    refuse_an_entry_that_names_no_host(&addr)?;
    let key: EdetPrivateKeyFile = serde_json::from_str(&fs::read_to_string(&paths.key)?)?;
    if id == peer_id_of_secret(&key.secret) {
        return Err(eyre::eyre!("{peer} is this node's own peer id"));
    }
    if config.consensus.p2p.persistent_peers.iter().any(|p| peer_id_in(p) == Some(id)) {
        return Err(eyre::eyre!("this home already lists peer id {id}"));
    }
    config.consensus.p2p.persistent_peers.push(addr);
    fs::write(&paths.config, toml::to_string_pretty(&config)?)?;
    Ok(())
}

/// Write `n` self-contained node homes under `home_dir/0`, `home_dir/1`, ...
/// (`home_dir/<i>/config/{config.toml,genesis.json,priv_validator_key.json}`),
/// all sharing one genesis built from edet's own dev founders
/// (`block::dev_secret`/`pubkey_of`, secrets `0..n-1`) rather than freshly
/// generated random keys — this is the edet-specific stand-in for the
/// vendored `testnet`/`init` commands (see this file's top doc comment for
/// why those aren't invoked directly). Always overwrites — callers wanting
/// to preserve an existing home should regenerate elsewhere. Returns the
/// validator set's fingerprint (`recovery::set_fingerprint`), what a wallet
/// of the dev chain is declared beside its chain id (`just dev`), as
/// `genesis init` prints it for a real one.
pub fn write_testnet(home_dir: &Path, n: usize) -> eyre::Result<[u8; 32]> {
    if n == 0 {
        return Err(eyre::eyre!("a testnet needs at least 1 node"));
    }

    // The harness chain holds every secret, so every key it names is proved
    // as a real ceremony's are, and every start checks the proofs.
    let validators: Vec<EdetGenesisEntry> = (0..n)
        .map(|i| {
            let secret = crate::block::dev_secret(i as u8);
            let public_key = crate::block::pubkey_of(&secret);
            let consensus = crate::block::dev_consensus_secret(i as u8);
            let address = State::address_of(crate::block::DEV_CHAIN_ID, &public_key);
            EdetGenesisEntry {
                address: EdetAddress(i as u64),
                public_key,
                consensus_key: Some(crate::block::pubkey_of(&consensus)),
                voting_power: 1,
                consensus_proof: Some(edet_state::possession::prove_consensus_key(
                    &consensus,
                    crate::block::DEV_CHAIN_ID,
                    &address,
                )),
            }
        })
        .collect();
    let genesis = EdetGenesis {
        seed_members: dev_seed_members(&validators),
        validators,
        chain_id: crate::block::DEV_CHAIN_ID.to_string(),
        root_salt: Some(DEV_ROOT_SALT),
        min_validators: None,
        seal_amounts: None,
        term: None,
        allow_blocking_power: false,

        recovery: None,
    };

    for i in 0..n {
        write_node_home(
            &home_dir.join(i.to_string()),
            &make_config(i, n),
            &genesis,
            crate::block::dev_consensus_secret(i as u8),
        )?;
    }

    Ok(crate::recovery::set_fingerprint(&genesis.validators))
}

/// Cluster-harness helper: write `tx` (already signed) as every node's
/// `seed_tx.json` under a testnet `write_testnet` already wrote — the "submit
/// a transaction" step of the loopback cluster test/`just malachite-cluster`,
/// read back by `EdetApp::start` above. Not part of `write_testnet` itself
/// (ordinary testnets boot with empty mempools); called separately, after it.
pub fn write_seed_tx(home_dir: &Path, n: usize, tx: &SignedTx) -> eyre::Result<()> {
    let json = serde_json::to_string(tx)?;
    for i in 0..n {
        fs::write(home_dir.join(i.to_string()).join("seed_tx.json"), &json)?;
    }
    Ok(())
}

/// The default solo consensus port — distinct from `write_testnet`'s cluster
/// range so a solo node and a cluster never collide on one machine.
pub const SOLO_CONSENSUS_PORT: usize = 28901;

/// `write_solo_home_on` at the default `SOLO_CONSENSUS_PORT`.
pub fn write_solo_home(home_dir: &Path, extra_members: usize) -> eyre::Result<()> {
    write_solo_home_on(home_dir, extra_members, SOLO_CONSENSUS_PORT)
}

/// Write a single node home directly under `home_dir` (not `home_dir/0`): one
/// sole validator (founder 0, power 1 — so it reaches quorum alone) plus
/// `extra_members` non-validator genesis members (founders 1..=extra_members,
/// power 0), so transactions between real member ids have valid parties while
/// the one validator still commits by itself. For the embedded-app / live
/// -submission path (a single in-process node) and its tests.
///
/// `consensus_port` is explicit because these ports are fixed per home, not
/// negotiated: two solo nodes alive at once (two tests running in parallel,
/// a dev instance beside a test) must be given different ones or the second
/// one's libp2p listener fails to bind.
pub fn write_solo_home_on(home_dir: &Path, extra_members: usize, consensus_port: usize) -> eyre::Result<()> {
    let mut validators = vec![EdetGenesisEntry {
        address: EdetAddress(0),
        public_key: crate::block::pubkey_of(&crate::block::dev_secret(0)),
        consensus_key: Some(crate::block::pubkey_of(&crate::block::dev_consensus_secret(0))),
        voting_power: 1,
        consensus_proof: None,
    }];
    for i in 1..=extra_members {
        validators.push(EdetGenesisEntry {
            address: EdetAddress(i as u64),
            public_key: crate::block::pubkey_of(&crate::block::dev_secret(i as u8)),
            consensus_key: None,
            voting_power: 0,
            consensus_proof: None,
        });
    }
    let genesis = EdetGenesis {
        seed_members: dev_seed_members(&validators),
        validators,
        chain_id: crate::block::DEV_CHAIN_ID.to_string(),
        root_salt: Some(DEV_ROOT_SALT),
        min_validators: None,
        seal_amounts: None,
        term: None,
        allow_blocking_power: false,

        recovery: None,
    };

    let mut config = make_config(0, 1);
    config.consensus.p2p.listen_addr = TransportProtocol::Tcp.multiaddr("127.0.0.1", consensus_port);
    config.consensus.p2p.persistent_peers = Vec::new();

    write_node_home(home_dir, &config, &genesis, crate::block::dev_consensus_secret(0))
}
