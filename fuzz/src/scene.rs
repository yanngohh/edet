//! The fixtures the targets share: a dev ledger, and a corridor partner that
//! holds real keys.

use ed25519_dalek::{Signer, SigningKey};

use edet_node::block::{dev_consensus_secret, pubkey_of};
use edet_state::attest::attest_digest;
use edet_state::types::{Evidence, Key};
use edet_state::State;

/// This ledger's chain id (`State::default`), as a partner names its reader.
pub const OURS: &str = "edet-dev";
/// The partner chain.
pub const PEER: &str = "edet-peer";

/// What the viewer-credential target asks the chain over, and the second it
/// asks it at: the credential's window is checked against this clock.
pub const CREDENTIAL_METHOD: &str = "GET";
pub const CREDENTIAL_TARGET: &str = "/members";
pub const CREDENTIAL_NOW: u64 = 1_800_000_000;

thread_local! {
    /// The dev ledger, built once a thread and kept: its founders' keys come
    /// from BIP39 phrases, which is most of what building one costs.
    static DEV: &'static State = Box::leak(Box::new(edet_node::serve::dev_genesis(3)));
}

/// Three dev founders, each a seed member and a validator.
pub fn dev_state() -> &'static State {
    DEV.with(|s| *s)
}

/// The consensus key the dev node of the credential target holds: founder 0's.
pub fn dev_node_key() -> Key {
    pubkey_of(&dev_consensus_secret(0))
}

/// A partner chain's validators: real signing keys, sorted by public key as the
/// registry holds them, each with one unit of power.
pub struct Partner {
    pub keys: Vec<SigningKey>,
}

/// The partner every target that reads evidence uses: three validators.
pub fn partner() -> Partner {
    let mut keys: Vec<SigningKey> = (0..3u8).map(|i| SigningKey::from_bytes(&[40u8.wrapping_add(i); 32])).collect();
    keys.sort_by_key(|k| k.verifying_key().to_bytes());
    Partner { keys }
}

impl Partner {
    pub fn public(&self, i: usize) -> Key {
        self.keys[i].verifying_key().to_bytes()
    }

    /// The set the ledger records for it.
    pub fn set(&self) -> Vec<(Key, u64)> {
        (0..self.keys.len()).map(|i| (self.public(i), 1)).collect()
    }

    pub fn sign(&self, i: usize, digest: &[u8; 32]) -> [u8; 64] {
        self.keys[i].sign(digest).to_bytes()
    }

    /// An answer `who` (indices into the set) attest: `body` served by `chain`
    /// at partner height `height` for `path`.
    pub fn attest(
        &self,
        who: &[usize],
        chain: &str,
        height: u64,
        path: &str,
        body: &[u8],
        nonce: [u8; 16],
    ) -> Evidence {
        let attestations = who
            .iter()
            .map(|&i| {
                let digest = attest_digest(chain, height, "GET", path, &nonce, body);
                (self.public(i), height, self.sign(i, &digest))
            })
            .collect();
        Evidence { path: path.into(), body: body.to_vec(), nonce, attestations }
    }
}
