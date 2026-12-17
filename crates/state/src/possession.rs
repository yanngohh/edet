//! **A consensus key proves it is held before the ledger names it.**
//!
//! A registration writes a key into public, replicated state, where it is
//! claimed (`apply::key_is_claimed`): nobody else can register it, seat it or
//! rotate onto it. Without a proof, a key published before it is registered
//! (a peer id carries the public key) could be parked by anybody, which
//! costs its holder the registration and every payment that names it. So
//! `Tx::SetConsensusKey` carries the key's own Ed25519 signature over the
//! message below, checked strictly, and a key that does not sign is not
//! registered.
//!
//! The message binds the CHAIN and the ACCOUNT. A proof minted for one ledger
//! proves nothing on another, and one minted for one account cannot be
//! carried to another's registration by whoever saw it travel: the member
//! address is fixed when the row is seated (`State::address_of`), so it is
//! what the operator knows before the registration exists.
//!
//! The layout is `attest::attest_digest`'s: a domain tag no vote, proposal,
//! transaction digest or attestation shares, then the chain id behind its
//! length as a little-endian `u64`, then the 20 address bytes. The tag is what
//! keeps a signature made here from ever verifying as anything else a
//! consensus key signs.
//!
//! The signer lives here too: the node's `keygen --prove`, the swarm and the
//! tests mint a proof with the one function the check reads its message from.
//! Nothing on the commit path signs.

use crate::types::Key;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

/// Separates a proof of possession from every other message a consensus key
/// signs.
pub const CONSENSUS_KEY_DOMAIN: &[u8] = b"edet-consensus-key-v1";

/// The bytes a consensus key signs to be registered for the member at
/// `address` on the chain `chain_id`.
pub fn consensus_key_message(chain_id: &str, address: &[u8; 20]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(CONSENSUS_KEY_DOMAIN.len() + 8 + chain_id.len() + 20);
    bytes.extend_from_slice(CONSENSUS_KEY_DOMAIN);
    crate::attest::push_len_prefixed(&mut bytes, chain_id.as_bytes());
    bytes.extend_from_slice(address);
    bytes
}

/// The public half of a consensus key's secret.
pub fn consensus_key_public(secret: &[u8; 32]) -> Key {
    SigningKey::from_bytes(secret).verifying_key().to_bytes()
}

/// The proof of possession a registration carries: the secret's signature
/// over [`consensus_key_message`].
pub fn prove_consensus_key(secret: &[u8; 32], chain_id: &str, address: &[u8; 20]) -> [u8; 64] {
    SigningKey::from_bytes(secret)
        .sign(&consensus_key_message(chain_id, address))
        .to_bytes()
}

/// Whether `proof` is `key`'s signature over [`consensus_key_message`]. Strict:
/// a key of small order or a malleable signature proves nothing, and a key
/// that is no point on the curve cannot be registered at all.
pub fn consensus_key_proves(key: &Key, chain_id: &str, address: &[u8; 20], proof: &[u8; 64]) -> bool {
    VerifyingKey::from_bytes(key)
        .and_then(|verifying| {
            verifying.verify_strict(&consensus_key_message(chain_id, address), &Signature::from_bytes(proof))
        })
        .is_ok()
}
