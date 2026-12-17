//! **What a validator signs about one answer it serves, and the fingerprint of
//! a validator set**: the two message layouts a corridor's evidence is
//! verified against (`corridor::verify_evidence`) and a wallet and a node
//! check an attested read with.
//!
//! They live in the state crate because a corridor's evidence is a validity
//! rule, and a validity rule has one definition; the node's `attest` module
//! re-exports them under their old names. The wallet reimplements both and
//! `just attest-fixture-check` holds the two together with vectors generated
//! from here.
//!
//! The digest is laid out like `engine_context::sign_bytes`: a domain tag no
//! vote, proposal or transaction digest shares, the chain id length-prefixed,
//! then every variable-length field length-prefixed, integers little-endian.
//! The tag is what keeps a signature over an answer from ever verifying as a
//! vote, and the nonce — sixteen bytes the reader chose for this request — is
//! what keeps an honest answer from being replayed later to pass off a row as
//! it stood before.

use sha2::{Digest, Sha256};

/// Separates an attestation from every other message a consensus key signs.
pub const ATTEST_DOMAIN: &[u8] = b"edet-attest-v1";
/// Separates the validator-set fingerprint from every other hash.
pub const VALSET_DOMAIN: &[u8] = b"edet-valset-v1";

fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().into()
}

/// Append `bytes` behind its length as a little-endian `u64`.
pub fn push_len_prefixed(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    out.extend_from_slice(bytes);
}

/// What a validator signs about one answer: that at a state no older than
/// `height`, `method path_and_query` answered with exactly `body`, for the
/// request that carried `nonce`.
pub fn attest_digest(chain_id: &str, height: u64, method: &str, path: &str, nonce: &[u8; 16], body: &[u8]) -> [u8; 32] {
    attest_digest_of(chain_id, height, method, path, nonce, &sha256(body))
}

/// `attest_digest` for a body already hashed: what a verifier of several
/// attestations of one body at several heights computes once a height, the
/// body's hash once.
pub fn attest_digest_of(
    chain_id: &str,
    height: u64,
    method: &str,
    path: &str,
    nonce: &[u8; 16],
    body_hash: &[u8; 32],
) -> [u8; 32] {
    let mut bytes = Vec::with_capacity(ATTEST_DOMAIN.len() + chain_id.len() + path.len() + 96);
    bytes.extend_from_slice(ATTEST_DOMAIN);
    push_len_prefixed(&mut bytes, chain_id.as_bytes());
    bytes.extend_from_slice(&height.to_le_bytes());
    push_len_prefixed(&mut bytes, method.as_bytes());
    push_len_prefixed(&mut bytes, path.as_bytes());
    bytes.extend_from_slice(nonce);
    bytes.extend_from_slice(body_hash);
    sha256(&bytes)
}

/// The SHA-256 of an answer's body, as the attestation message carries it.
pub fn body_hash(body: &[u8]) -> [u8; 32] {
    sha256(body)
}

/// The fingerprint of a validator set: every `(consensus key, power)`, sorted
/// by key so the order a node happens to hold them in is not part of it.
/// This is what a network declaration and a pay QR carry beside the chain id.
pub fn set_fingerprint(set: &[([u8; 32], u64)]) -> [u8; 32] {
    let mut sorted: Vec<&([u8; 32], u64)> = set.iter().collect();
    sorted.sort_by_key(|a| a.0);
    let mut bytes = Vec::with_capacity(VALSET_DOMAIN.len() + 8 + sorted.len() * 40);
    bytes.extend_from_slice(VALSET_DOMAIN);
    bytes.extend_from_slice(&(sorted.len() as u64).to_le_bytes());
    for (key, power) in sorted {
        bytes.extend_from_slice(key);
        bytes.extend_from_slice(&power.to_le_bytes());
    }
    sha256(&bytes)
}
