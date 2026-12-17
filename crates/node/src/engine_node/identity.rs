//! Who this node is: its member address resolved against the ledger, and what the ledger
//! says it may sign.

use ed25519_dalek::SigningKey;

use edet_state::State;

use crate::engine_context::EdetAddress;

use super::genesis::EdetGenesis;

// ---------------------------------------------------------------------------
// Who this node is, and what the ledger says it may sign
// ---------------------------------------------------------------------------

/// **Which member a home validates for, before the ledger has been read.**
///
/// The home's declaration (`EdetConfig::member`, which `init` writes) when it
/// has one; otherwise the genesis entry whose consensus key the home holds —
/// how a home written before the declaration existed was always resolved.
/// Never from the key material alone: an address is a stable `MemberId`, and a
/// member's consensus key changes under it.
///
/// The genesis alone would refuse a validator the ledger seated after genesis,
/// and a node that rotated its key and restarted on the new one. It still
/// refuses what it can see without the ledger: a held key that is a founder's MEMBER key (a validator
/// signs with its consensus key; a member key on a server is an economic
/// identity on a server), and a declaration that contradicts the entry this
/// key founded.
pub fn resolve_member(declared: Option<u64>, held: &[[u8; 32]], genesis: &EdetGenesis) -> eyre::Result<EdetAddress> {
    if let Some(v) = genesis.validators.iter().find(|v| held.contains(&v.public_key)) {
        return Err(eyre::eyre!(
            "this node's key file holds member {}'s MEMBER key: a validator signs with its consensus key, and a \
             member key on a server is an economic identity on a server",
            v.address.0
        ));
    }
    let founded: Vec<EdetAddress> = genesis
        .validators
        .iter()
        .filter(|v| v.consensus_key.is_some_and(|k| held.contains(&k)))
        .map(|v| v.address)
        .collect();
    match (declared, founded.as_slice()) {
        (_, [a, b, ..]) => Err(eyre::eyre!(
            "this home holds the genesis consensus keys of both member {} and member {}: one node is one validator",
            a.0,
            b.0
        )),
        (Some(d), [a]) if d != a.0 => Err(eyre::eyre!(
            "config.toml declares member {d}, but the genesis records this home's consensus key for member {}",
            a.0
        )),
        (Some(d), _) => Ok(EdetAddress(d)),
        (None, [a]) => Ok(*a),
        (None, []) => Err(eyre::eyre!(
            "no genesis entry names this home's consensus key, and config.toml declares no member. A validator \
             the ledger seats after genesis is written with `malachite init --member ID`"
        )),
    }
}

/// **A staged key the ledger has given to somebody else is dropped, not
/// refused.** A registration carries the key's own proof of possession, so
/// only a holder of the staged key can have registered it for another member:
/// a copy of the file that reached another operator, or a key an operator
/// registered for two members. Refused like the primary, that was a validator
/// which would not start at its next restart; dropped, the node boots on its
/// primary and the ledger's registration is simply unreachable for this key —
/// the ring signs only with a key the ledger names for THIS member, and
/// `SetConsensusKey` refuses a claimed one, so a fresh `keygen --prove` is the
/// answer. The primary (`keys[0]`) is never dropped here: a primary claimed
/// elsewhere is the wrong home, which `check_against_ledger` refuses.
pub fn drop_staged_claimed_elsewhere(own: EdetAddress, keys: Vec<SigningKey>, state: &State) -> Vec<SigningKey> {
    keys.into_iter()
        .enumerate()
        .filter_map(|(i, k)| {
            let public = k.verifying_key().to_bytes();
            let holder = state.member_of_key(&public).or_else(|| {
                state
                    .members
                    .values()
                    .find(|m| m.id != own.0 && m.consensus_key == Some(public))
                    .map(|m| m.id)
            });
            match holder {
                Some(m) if i > 0 => {
                    say!(
                        "not using the staged consensus key {}: the ledger gives it to member {m}, whose \
                         registration carried this key's own proof, so a copy of it is held there; mint another \
                         with keygen --prove and register that",
                        crate::block::hex32(&public)
                    );
                    None
                }
                _ => Some(k),
            }
        })
        .collect()
}

/// **What the replayed ledger says this node is**, refused where it
/// contradicts the home and stated where it only limits it.
///
/// Refused: a held key the ledger knows as some member's MEMBER key, and a
/// held key it registers as ANOTHER member's consensus key — either is the
/// wrong home on this host, and signing with it is at best a vote that counts
/// nowhere.
///
/// Stated, and booted: a node whose member is not on the ledger yet, holds no
/// registered key, holds a key other than the one registered, or holds no
/// voting power. It follows — syncs, serves reads, signs votes nobody counts —
/// and starts counting at the height the ledger names one of its keys with
/// power behind it, without a restart (`KeyRing`). A fresh home has replayed
/// nothing, so "not on the ledger yet" is how every late validator boots.
pub fn check_against_ledger(own: EdetAddress, held: &[[u8; 32]], state: &State, height: u64) -> eyre::Result<String> {
    for key in held {
        if let Some(m) = state.member_of_key(key) {
            return Err(eyre::eyre!(
                "this node holds member {m}'s MEMBER key: a validator signs with its consensus key, and a member \
                 key on a server is an economic identity on a server"
            ));
        }
        if let Some(m) = state.members.values().find(|m| m.id != own.0 && m.consensus_key == Some(*key)) {
            return Err(eyre::eyre!(
                "the ledger at height {height} registers {} as member {}'s consensus key, and this home is \
                 member {}'s",
                crate::block::hex32(key),
                m.id,
                own.0
            ));
        }
    }
    let Some(member) = state.members.get(&own.0) else {
        return Ok(format!(
            "member {} is not on the ledger this node has replayed (height {height}): it follows, and votes from \
             the height the ledger seats it with a registered key and power",
            own.0
        ));
    };
    let power = state.validators.get(&own.0).copied().unwrap_or(0);
    Ok(match member.consensus_key {
        None => format!(
            "member {} has registered no consensus key at height {height}: this node follows until \
             SetConsensusKey names one of its keys",
            own.0
        ),
        Some(k) if !held.contains(&k) => format!(
            "the ledger at height {height} names consensus key {} for member {}, which this node does not hold: \
             it follows until that key is staged as next_validator_key.json",
            crate::block::hex32(&k),
            own.0
        ),
        Some(_) if power == 0 => format!(
            "member {} holds no voting power at height {height}: this node follows, and votes from the height \
             governance grants it some",
            own.0
        ),
        Some(k) => format!(
            "validator {} votes with consensus key {} (power {power} at height {height})",
            own.0,
            crate::block::hex32(&k)
        ),
    })
}
