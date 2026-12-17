//! The pending-signature pool, run under the node's signing scheme.
//!
//! The pool itself — entries keyed by digest, the fair share, the tombstones,
//! invitations, declines — is `edet_view::pending`, one implementation that a
//! simulation calls too. What the node adds is the scheme it runs under: an
//! envelope signs `block::tx_digest`, and a signature is Ed25519. The functions
//! below are the pool's checks with that scheme passed, so the door here and
//! `PendingPool::sign` inside still call one function and enforce one rule —
//! under the node lock, with every signature they ask about verified before it
//! was taken (`PreVerified`).

use edet_state::types::{Key, MemberId, Party};
use edet_state::{State, Tx};

pub use edet_view::pending::{
    decline_message, invite_message, invite_signers, Completed, Invite, PendingDeclineReq, PendingEntry, PendingList,
    PendingPool, PendingSignReq, SignOutcome, MAX_INVITED_PER_MEMBER,
};

use crate::block::{tx_digest, SignedTx};

/// The node's scheme: the consensus envelope digest, verified as Ed25519.
pub struct Ed25519;

impl edet_view::pending::Scheme for Ed25519 {
    fn digest(&self, chain_id: &str, tx: &Tx, nonce: &[u8; 16], not_after_epoch: u64) -> Option<[u8; 32]> {
        tx_digest(chain_id, tx, nonce, not_after_epoch).ok()
    }

    fn verify(&self, key: &Key, message: &[u8], signature: &[u8]) -> bool {
        ed25519_verify(key, message, signature)
    }
}

/// **One Ed25519 verification**, the curve operation every signature the
/// client surface checks costs: a viewer credential (`auth`), a co-signature
/// or a decline (`driver::pending_sign`, `driver::pending_decline`), a dry
/// run's claimed signers (`views::counted_signers`).
///
/// **None of them runs under the node lock**, the lock every commit needs: a
/// caller reads the few facts it checks against under a short lock, lets go,
/// verifies here, and takes the lock again for what the answer writes. Up to
/// `http::MAX_SIGNERS` of these behind one request, held under the lock, held
/// every block the engine commits behind that request
/// (`serve::tests::no_signature_is_verified_under_the_node_lock` counts them).
pub(crate) fn ed25519_verify(key: &Key, message: &[u8], signature: &[u8]) -> bool {
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    #[cfg(test)]
    super::driver::lock_probe::verified();
    let Ok(vk) = VerifyingKey::from_bytes(key) else { return false };
    let Ok(sig) = Signature::from_slice(signature) else { return false };
    vk.verify(message, &sig).is_ok()
}

/// **The node's scheme with its signatures already checked**, for the pool's
/// rules run under the node lock.
///
/// The pool asks its scheme at every place it checks a signature, so the door
/// and the room enforce one rule (`edet_view::pending`). Run under
/// [`Ed25519`] those asks are curve operations under the lock; run under this,
/// each is answered from the signatures the caller verified BEFORE taking it:
/// exactly the `(key, message, signature)` triples [`ed25519_verify`] accepted,
/// and nothing else. A triple it was not given answers `false`, so a check the
/// caller did not anticipate refuses rather than passes.
pub struct PreVerified {
    verified: Vec<(Key, Vec<u8>, Vec<u8>)>,
}

impl PreVerified {
    /// Verify each triple now, off the lock, and keep the ones that hold.
    pub fn check(candidates: Vec<(Key, Vec<u8>, Vec<u8>)>) -> PreVerified {
        PreVerified {
            verified: candidates
                .into_iter()
                .filter(|(key, message, signature)| ed25519_verify(key, message, signature))
                .collect(),
        }
    }
}

impl edet_view::pending::Scheme for PreVerified {
    fn digest(&self, chain_id: &str, tx: &Tx, nonce: &[u8; 16], not_after_epoch: u64) -> Option<[u8; 32]> {
        tx_digest(chain_id, tx, nonce, not_after_epoch).ok()
    }

    fn verify(&self, key: &Key, message: &[u8], signature: &[u8]) -> bool {
        self.verified
            .iter()
            .any(|(k, m, s)| k == key && m.as_slice() == message && s.as_slice() == signature)
    }
}

/// What a co-sign request asks the pool to verify, read off the request and
/// the chain it names: its signer's signature over the envelope digest, and,
/// where it carries one, the invitation's signature under each key that may
/// have signed it (`invite_signers`, read under a short lock: the key the
/// invitation names where the inviter signs with it, else each key it signs
/// with now, at most `MAX_KEYS_PER_ACCOUNT`). Everything [`PreVerified`] will
/// be asked under the lock, and nothing else.
pub fn sign_candidates(chain_id: &str, req: &PendingSignReq, invite_signers: &[Key]) -> Vec<(Key, Vec<u8>, Vec<u8>)> {
    let mut out = Vec::new();
    if let Ok(digest) = tx_digest(chain_id, &req.tx, &req.nonce, req.not_after_epoch) {
        out.push((req.signer, digest.to_vec(), req.signature.clone()));
    }
    if let Some(inv) = &req.invite {
        let message = invite_message(chain_id, &inv.key, inv.not_after_secs, &inv.nonce);
        for key in invite_signers {
            out.push((*key, message.clone(), inv.signature.clone()));
        }
    }
    out
}

/// `edet_view::pending::invited_by` under the node's scheme, its signatures
/// checked already ([`PreVerified`]).
pub fn invited_by(scheme: &PreVerified, state: &State, req: &PendingSignReq, now_secs: u64) -> Option<(MemberId, Key)> {
    edet_view::pending::invited_by(scheme, state, req, now_secs)
}

/// `edet_view::pending::verified_signer` under the node's scheme, its
/// signatures checked already ([`PreVerified`]).
pub fn verified_signer(scheme: &PreVerified, state: &State, req: &PendingSignReq, digest: &[u8; 32]) -> Option<Party> {
    edet_view::pending::verified_signer(scheme, state, req, digest)
}

/// `edet_view::pending::request_digest` under the node's scheme.
pub fn request_digest(state: &State, req: &PendingSignReq) -> Option<[u8; 32]> {
    edet_view::pending::request_digest(&Ed25519, state, req)
}

impl From<Completed> for SignedTx {
    fn from(c: Completed) -> Self {
        SignedTx {
            tx: c.tx,
            nonce: c.nonce,
            not_after_epoch: c.not_after_epoch,
            signers: c.signers,
            signatures: c.signatures,
        }
    }
}
