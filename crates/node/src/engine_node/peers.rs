//! Peers: the names in the peer list resolved once at boot, one connection per pair, and
//! the admitted set.

use malachitebft_app_channel::app::types::Keypair;
use multiaddr::{Multiaddr, PeerId};

use edet_state::State;

use super::genesis::EdetGenesis;
use super::EdetConfig;

// ---------------------------------------------------------------------------
// Peer names, resolved once at boot
// ---------------------------------------------------------------------------

/// **Rewrite every DNS peer address to a literal before the transport sees
/// one, and refuse the configurations that would make a name arrive later.**
///
/// `just audit` carries RUSTSEC-2026-0119 — quadratic name compression in
/// `hickory-proto`, reached through `libp2p-dns` under Malachite's network
/// crates, with no fixed version available under `libp2p-dns` 0.44 — on the
/// argument that nothing here resolves a name. Before this function that was a
/// property of the CONFIGURATIONS this repo writes, which are all `/ip4/`
/// literals, and not of the binary: a federation that named its validators by
/// DNS turned the advisory back on, and no gate would have said so. It is a
/// property of the code now, and `a_dns_peer_is_resolved_at_boot_and_never_
/// dialed_by_name` is what checks it.
///
/// Three refusals, because a rewrite alone would not be enough:
///
/// * **discovery**, which learns addresses from peers at run time — a
///   discovered address may be a name, and it arrives long past boot;
/// * **`/dnsaddr/`**, which is resolved by a TXT lookup that yields further
///   multiaddrs, so there is no single `(host, port)` to hand the system
///   resolver;
/// * **a name in the listen address**, which is not an endpoint to reach but
///   an interface to bind, and a name is never one.
///
/// Resolution is `std::net::ToSocketAddrs` — the system resolver, in the
/// standard library, not hickory — so the compiled advisory is unreachable
/// rather than merely unused. It happens ONCE, at boot: a DNS change needs a
/// node restart, which is the cost this buys the reachability argument with.
pub(super) fn resolve_peer_names(config: &mut EdetConfig) -> eyre::Result<()> {
    use multiaddr::Protocol;

    let p2p = &mut config.consensus.p2p;
    if p2p.discovery.enabled {
        eyre::bail!(
            "peer discovery is off by design: a discovered address may be a name, and this node never \
             resolves one on the wire — set consensus.p2p.discovery.enabled = false and name the peers"
        );
    }
    if p2p.listen_addr.iter().any(|p| is_name(&p)) {
        eyre::bail!(
            "the listen address {} carries a DNS name: a listen address is the interface to bind, \
             which is always a literal",
            p2p.listen_addr
        );
    }
    let mut resolved = Vec::with_capacity(p2p.persistent_peers.len());
    for peer in &p2p.persistent_peers {
        if peer.iter().any(|p| matches!(p, Protocol::Dnsaddr(_))) {
            eyre::bail!(
                "the peer address {peer} is a /dnsaddr/: it resolves to further multiaddrs through a TXT \
                 lookup rather than to one host and port, so this node cannot rewrite it — name the \
                 validator's address directly"
            );
        }
        let rewritten = resolve_peer(peer)?;
        refuse_an_entry_without_an_address(&rewritten)?;
        if &rewritten != peer {
            println!("resolved peer {peer} to {rewritten} — a name is read once, at boot");
        }
        resolved.push(rewritten);
    }
    p2p.persistent_peers = resolved;
    Ok(())
}

/// **Every peer entry says where its validator is**: an `/ip4/` or `/ip6/`
/// once a name is read (`resolve_peer`), then the `/p2p/<peer id>`. An entry
/// of the id alone cannot be dialed, and the config lists every validator with
/// its address whichever side dials, so one without is a pasted id that names
/// nobody this node can reach.
fn refuse_an_entry_without_an_address(peer: &Multiaddr) -> eyre::Result<()> {
    use multiaddr::Protocol;
    if peer.iter().any(|p| matches!(p, Protocol::Ip4(_) | Protocol::Ip6(_))) {
        return Ok(());
    }
    eyre::bail!(
        "the peer address {peer} carries no /ip4/ or /ip6/ address: every entry says where its validator is, \
         then ends in the /p2p/<peer id> `keygen` printed, whichever side of the pair dials"
    )
}

/// The same asked before a name is read, by `init` and `add-peer`: an entry
/// must carry an address or a name that becomes one at boot.
pub(super) fn refuse_an_entry_that_names_no_host(peer: &Multiaddr) -> eyre::Result<()> {
    use multiaddr::Protocol;
    if peer
        .iter()
        .any(|p| is_name(&p) || matches!(p, Protocol::Ip4(_) | Protocol::Ip6(_)))
    {
        return Ok(());
    }
    eyre::bail!(
        "the peer address {peer} names no host: every entry is /ip4/A.B.C.D/tcp/PORT/p2p/<peer id> (or /ip6/, or \
         a /dns4/ name read once at boot), whichever side of the pair dials"
    )
}

/// Does this component name a host rather than address one?
pub(super) fn is_name(p: &multiaddr::Protocol<'_>) -> bool {
    use multiaddr::Protocol;
    matches!(p, Protocol::Dns(_) | Protocol::Dns4(_) | Protocol::Dns6(_) | Protocol::Dnsaddr(_))
}

/// One peer address with its `/dns*/` component replaced by the literal the
/// system resolver answers with, and everything else — the transport, the
/// port, a trailing `/p2p/<peer id>` — carried through untouched.
///
/// The family the component named is honoured: `/dns4/` takes the first IPv4
/// answer and `/dns6/` the first IPv6 one, while `/dns/` takes the first of
/// either. "First" is over an ORDER this function imposes rather than the
/// resolver's, because a resolver is free to rotate its answers and two
/// validators reading the same name must not disagree about which host they
/// are talking to.
fn resolve_peer(peer: &multiaddr::Multiaddr) -> eyre::Result<multiaddr::Multiaddr> {
    use multiaddr::{Multiaddr, Protocol};
    use std::net::{IpAddr, SocketAddr, ToSocketAddrs};

    let components: Vec<Protocol<'_>> = peer.iter().collect();
    let Some(at) = components.iter().position(is_name) else {
        return Ok(peer.clone());
    };
    let host = match &components[at] {
        Protocol::Dns(h) | Protocol::Dns4(h) | Protocol::Dns6(h) => h.to_string(),
        // `Dnsaddr` is refused by the caller, and `is_name` names no other
        // variant, so this arm is unreachable by construction.
        other => eyre::bail!("{other} is not a resolvable name"),
    };
    // A port is needed to ask the resolver at all, and it is also the thing
    // that makes the address dialable: a peer entry without one is malformed
    // however it named its host.
    let Some(Protocol::Tcp(port)) = components.iter().find(|p| matches!(p, Protocol::Tcp(_))) else {
        eyre::bail!("the peer address {peer} names a host but no TCP port, so there is nothing to dial");
    };
    let mut answers: Vec<SocketAddr> = (host.as_str(), *port)
        .to_socket_addrs()
        .map_err(|e| eyre::eyre!("the peer name {host} did not resolve: {e}"))?
        .collect();
    answers.sort();
    let want_v4 = matches!(components[at], Protocol::Dns4(_));
    let want_v6 = matches!(components[at], Protocol::Dns6(_));
    let ip = answers
        .iter()
        .map(SocketAddr::ip)
        .find(|ip| match ip {
            IpAddr::V4(_) => !want_v6,
            IpAddr::V6(_) => !want_v4,
        })
        .ok_or_else(|| {
            eyre::eyre!("the peer name {host} resolved, but to no address of the family {} asks for", components[at])
        })?;
    let mut out = Multiaddr::empty();
    for (i, c) in components.iter().enumerate() {
        if i == at {
            out.push(match ip {
                IpAddr::V4(v4) => Protocol::Ip4(v4),
                IpAddr::V6(v6) => Protocol::Ip6(v6),
            });
        } else {
            out.push(c.clone());
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// One connection per pair: the lower peer id dials
// ---------------------------------------------------------------------------

/// **Every pair of validators keeps ONE connection, because only one side
/// dials it.** Two validators that name each other dial each other at boot
/// and after every repair and hold two TCP connections; gossipsub hands a
/// message to whichever is ready and keeps no order between them, so a
/// proposal's parts arrive with the close before the hash, the stream is
/// refused, and with three live validators of four one Nil prevote fails the
/// round. Measured with the fourth validator paused, 90 s: 69 and 70 blocks
/// on one connection per pair against 16 and 26 on two.
///
/// The rule is a function of the two peer ids alone, so both sides reach it
/// without a message and without a patch to the transport: a validator dials
/// the peers whose id is greater than its own and is dialed by the rest.
/// Upstream does everything else with discovery off — an inbound connection
/// is kept for the life of the process, a configured peer is dialed again
/// whenever it is not connected, a close clears the dial history — so the
/// second connection never exists and there is nothing to tie-break or to
/// close. A cap on connections per peer is not this: it closes the newer
/// connection on each side, the two sides need not agree which that is, and
/// a connection closed at identify time can be the one carrying gossipsub's
/// one-time subscription announcement.
///
/// So every peer entry says WHO it names, a trailing `/p2p/<peer id>`, which
/// also makes the dial an authenticated one; `config.toml` lists the whole
/// set, and what this node dials is decided here, at boot, from its own key.
/// An entry without an id is refused, and so is one naming this node.
///
/// The peer id is the transport's identity and follows the consensus key, so
/// rotating a consensus key changes what every peer's config names.
///
/// Answers `(dialed by this node, dialed by the peer)`.
pub(super) fn split_by_dialer(local: &PeerId, peers: &[Multiaddr]) -> eyre::Result<(Vec<Multiaddr>, Vec<Multiaddr>)> {
    let mut dials = Vec::new();
    let mut dialed_by = Vec::new();
    for peer in peers {
        let id = peer_id_in(peer).ok_or_else(|| {
            eyre::eyre!(
                "the peer address {peer} carries no /p2p/<peer id>: a pair of validators keeps one connection, \
                 dialed by the lower peer id, so every peer entry must say who it names — `keygen` prints a \
                 validator's peer id beside its consensus key"
            )
        })?;
        match id.cmp(local) {
            std::cmp::Ordering::Equal => eyre::bail!("the peer address {peer} names this node's own peer id {local}"),
            std::cmp::Ordering::Greater => dials.push(peer.clone()),
            std::cmp::Ordering::Less => dialed_by.push(peer.clone()),
        }
    }
    Ok((dials, dialed_by))
}

/// The `/p2p/<peer id>` component of a peer address, if it carries one.
pub(super) fn peer_id_in(peer: &Multiaddr) -> Option<PeerId> {
    peer.iter().find_map(|p| match p {
        multiaddr::Protocol::P2p(id) => Some(id),
        _ => None,
    })
}

/// **What the transport is handed: the peers this node dials by their
/// address, and the peers that dial it by their id alone**, `/p2p/<peer id>`.
///
/// `load_config` turns on upstream's `persistent_peers_only`, which refuses,
/// when a peer identifies itself, a peer id no entry here names. A peer that
/// dials this node must therefore be named too, and an entry carrying an
/// address would be dialed as well, the two connections `split_by_dialer`
/// exists to prevent. An entry of the id alone is one upstream recognises
/// and never dials (`dial_bootstrap_nodes` skips it). Upstream reads the
/// `/p2p/` of every entry, whatever precedes it (`is_pinned_persistent_peer`),
/// so both forms keep their peer admitted across every disconnect
/// (`the_peer_gate_admits_every_configured_id_and_refuses_at_its_identity`).
pub(super) fn admitted_peers(dials: Vec<Multiaddr>, dialed_by: &[Multiaddr]) -> Vec<Multiaddr> {
    let named = dialed_by
        .iter()
        .filter_map(peer_id_in)
        .map(|id| Multiaddr::empty().with(multiaddr::Protocol::P2p(id)));
    dials.into_iter().chain(named).collect()
}

/// The libp2p peer id a validator with this consensus secret dials with: the
/// identity `get_keypair` hands the transport, and what its peers name it by.
pub fn peer_id_of_secret(secret: &[u8; 32]) -> PeerId {
    Keypair::ed25519_from_bytes(*secret)
        .expect("a 32-byte Ed25519 secret is always a valid libp2p keypair")
        .public()
        .to_peer_id()
}

/// The libp2p peer id of a consensus PUBLIC key, which is what the genesis
/// carries, so an operator's `--peers` entry can be checked against the
/// ceremony and `keygen` can print what the peers will name.
pub fn peer_id_of_public(public: &[u8; 32]) -> eyre::Result<PeerId> {
    let key = libp2p_identity::ed25519::PublicKey::try_from_bytes(public)
        .map_err(|e| eyre::eyre!("{} is not an Ed25519 public key: {e}", crate::block::hex32(public)))?;
    Ok(libp2p_identity::PublicKey::from(key).to_peer_id())
}

/// **The addresses more peers are listed at than the cap per address admits**,
/// with how many: an IPv4 address whole, an IPv6 one by its /64, as upstream
/// keys its limit. Upstream gives its cap to nobody in particular, so the
/// validator that peers dial refuses the ones beyond it.
pub(super) fn crowded_addresses(peers: &[Multiaddr], cap: usize) -> Vec<(std::net::IpAddr, usize)> {
    use multiaddr::Protocol;
    use std::net::{IpAddr, Ipv6Addr};
    let mut at: std::collections::BTreeMap<IpAddr, usize> = Default::default();
    for peer in peers {
        let address = peer.iter().find_map(|p| match p {
            Protocol::Ip4(ip) => Some(IpAddr::V4(ip)),
            Protocol::Ip6(ip) => {
                let s = ip.segments();
                Some(IpAddr::V6(Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0)))
            }
            _ => None,
        });
        if let Some(address) = address {
            *at.entry(address).or_default() += 1;
        }
    }
    at.into_iter().filter(|&(_, peers)| peers > cap).collect()
}

/// The configured peers whose id no consensus key the ledger or the genesis
/// records derives to, one sentence each. Not a refusal: a validator's peer
/// entry is written before the ledger registers that validator's key, and a
/// connection to it simply waits.
pub fn unregistered_peers(peers: &[Multiaddr], state: &State, genesis: &EdetGenesis) -> Vec<String> {
    let known: Vec<PeerId> = state
        .members
        .values()
        .filter_map(|m| m.consensus_key)
        .chain(genesis.validators.iter().filter_map(|v| v.consensus_key))
        .filter_map(|k| peer_id_of_public(&k).ok())
        .collect();
    peers
        .iter()
        .filter_map(|p| peer_id_in(p).map(|id| (p, id)))
        .filter(|(_, id)| !known.contains(id))
        .map(|(p, id)| {
            format!(
                "peer {p}: no consensus key this node's ledger registers derives to {id}, so that connection waits \
                 until one does or the entry is corrected"
            )
        })
        .collect()
}
