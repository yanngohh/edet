//! **The pass: what a validator signs about one member for a seller with no
//! node answering.**
//!
//! A buyer's wallet reads it while online (`GET /pass/<id>`, the member's own
//! read) and shows it to a seller when neither reaches a node. It says that
//! the member is seated, not suspended and not leaving, with no rotation of
//! its keys pending and its row not waiting to be retired (a validator signs
//! no pass otherwise: `serve::views::pass`), names the keys its purchases are
//! signed with, the epoch it
//! was read at and the epoch it is good until, where the member's count stands
//! (`top`, the highest point the ledger has recorded) and its ceiling (`top`
//! and the capacity a stretch from it may draw, rounded down:
//! `edet_state::count::Figures::ceiling`). A purchase signed offline claims a
//! stretch from where the buyer's wallet stands to no further than the
//! ceiling, and the rest is an IOU from the start.
//!
//! **The ledger verifies no pass.** It reads only the epoch an offline
//! purchase names its pass by (`OfflineTerms`), and orders the cover of the
//! member's offline purchases by the count whatever pass was shown. The pass
//! is the wallets' business: the seller's believes it when validators holding
//! more than a third of the voting power signed the same bytes, as it
//! believes any figure. What it says of the cover is a figure at the read,
//! not a reservation: the member's own purchases made online, and other
//! members', draw the capacity first come until the offline purchase reaches
//! the ledger.
//!
//! **Canonical bytes, signed inside the answer.** The member's read is
//! answered sealed to it, and the attestation of a read covers the sealed
//! bytes, which nobody but the member can open: a seller could verify
//! nothing. So the validator signs these bytes with its consensus key, in a
//! domain of their own (`PASS_DOMAIN`), and the answer carries the bytes, the
//! key and the signature. The layout is `crate::attest`'s: the domain tag,
//! the chain id length-prefixed, the member, the keys counted and in
//! ascending order, then the epochs and the count's two figures, integers
//! little-endian. One meaning has one encoding (`Pass::from_bytes` refuses
//! anything `Pass::to_bytes` would not write), so two validators that agree
//! sign the same bytes.
//!
//! **When two validators' bytes differ.** Validators a few heights apart may
//! read different capacities; the rounding (`count::round_down`) keeps their
//! ceilings equal unless one crossed a step, and the other fields move only at
//! the member's own acts, an epoch boundary or a vote on the pass life. A
//! wallet groups the passes it gathered by their bytes and keeps a group whose
//! signers hold more than a third of the power. Where none does, it asks the
//! laggards again once they have caught up; where that fails too, it may keep
//! one pass per signer and show a seller the lowest ceiling, the highest top
//! and the earliest end among signers holding more than a third together,
//! since any such group holds an honest validator.

use ed25519_dalek::{Signature, VerifyingKey};
use edet_kernel::constants as k;
use edet_state::attest::push_len_prefixed;
use edet_state::corridor::MAX_CHAIN_ID_LEN;
use edet_state::count::MAX_COUNT;
use edet_state::types::Key;

/// Separates a pass from every other message a consensus key signs.
pub const PASS_DOMAIN: &[u8] = b"edet-pass-v1";

/// The most keys a pass names: the most an account holds
/// (`apply::MAX_KEYS_PER_ACCOUNT`).
pub const MAX_PASS_KEYS: usize = edet_state::apply::MAX_KEYS_PER_ACCOUNT;

/// The longest a pass's bytes can be, refused unread past it.
pub const MAX_PASS_BYTES: usize = PASS_DOMAIN.len() + 8 + MAX_CHAIN_ID_LEN + 8 + 8 + 32 * MAX_PASS_KEYS + 4 * 8;

/// **One pass**, as its bytes say it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pass {
    pub chain_id: String,
    pub member: u64,
    /// The keys the member's purchases are signed with, ascending.
    pub keys: Vec<Key>,
    /// The epoch the validator read the ledger at.
    pub read_epoch: u64,
    /// The last epoch a seller takes the pass in: `read_epoch` and the pass
    /// life (`Params::pass_life_epochs`).
    pub good_until: u64,
    /// The highest point of the member's count the ledger has recorded, minor
    /// units.
    pub top: u64,
    /// How far a stretch from `top` may reach and expect cover, minor units.
    pub ceiling: u64,
}

/// **Why bytes are not a pass this verifier takes.**
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassError {
    /// Another domain, bytes cut short or running past the pass, or more than
    /// `MAX_PASS_BYTES`.
    Malformed,
    /// A chain id empty, longer than `MAX_CHAIN_ID_LEN` or not UTF-8.
    ChainId,
    /// No key, more than `MAX_PASS_KEYS`, or keys not strictly ascending.
    Keys,
    /// An end not after the read, or more than `k::MAX_PASS_LIFE_EPOCHS`
    /// after it.
    Life,
    /// A top above the ceiling, or a ceiling past `MAX_COUNT`.
    Count,
    /// A key that is no point of the curve, or a signature that does not
    /// verify over the bytes.
    Signature,
}

impl Pass {
    /// The bytes a validator signs the digest of (`digest`).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(PASS_DOMAIN.len() + self.chain_id.len() + 32 * self.keys.len() + 56);
        out.extend_from_slice(PASS_DOMAIN);
        push_len_prefixed(&mut out, self.chain_id.as_bytes());
        out.extend_from_slice(&self.member.to_le_bytes());
        out.extend_from_slice(&(self.keys.len() as u64).to_le_bytes());
        for key in &self.keys {
            out.extend_from_slice(key);
        }
        for x in [self.read_epoch, self.good_until, self.top, self.ceiling] {
            out.extend_from_slice(&x.to_le_bytes());
        }
        out
    }

    /// **The pass `bytes` say**, refused where they are anything `to_bytes`
    /// would not write: what parses here writes back to the same bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Pass, PassError> {
        if bytes.len() > MAX_PASS_BYTES {
            return Err(PassError::Malformed);
        }
        let mut r = Reader(bytes);
        if r.take(PASS_DOMAIN.len())? != PASS_DOMAIN {
            return Err(PassError::Malformed);
        }
        let len = r.u64()?;
        if len == 0 || len > MAX_CHAIN_ID_LEN as u64 {
            return Err(PassError::ChainId);
        }
        let chain_id = std::str::from_utf8(r.take(len as usize)?)
            .map_err(|_| PassError::ChainId)?
            .to_string();
        let member = r.u64()?;
        let count = r.u64()?;
        if count == 0 || count > MAX_PASS_KEYS as u64 {
            return Err(PassError::Keys);
        }
        let mut keys: Vec<Key> = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let mut key = [0u8; 32];
            key.copy_from_slice(r.take(32)?);
            if keys.last().is_some_and(|last| *last >= key) {
                return Err(PassError::Keys);
            }
            keys.push(key);
        }
        let (read_epoch, good_until, top, ceiling) = (r.u64()?, r.u64()?, r.u64()?, r.u64()?);
        if !r.0.is_empty() {
            return Err(PassError::Malformed);
        }
        if good_until <= read_epoch || good_until - read_epoch > k::MAX_PASS_LIFE_EPOCHS {
            return Err(PassError::Life);
        }
        if top > ceiling || ceiling > MAX_COUNT {
            return Err(PassError::Count);
        }
        Ok(Pass { chain_id, member, keys, read_epoch, good_until, top, ceiling })
    }
}

/// **What a validator signs about a pass**: the SHA-256 of its bytes, which
/// begin with `PASS_DOMAIN`.
pub fn digest(bytes: &[u8]) -> [u8; 32] {
    crate::block::sha256(bytes)
}

/// **The pass `bytes` say, if `key` signed them**: parsed first, so bytes no
/// honest validator writes cost no curve operation, then the signature
/// checked strictly over `digest(bytes)`. Whether `key` is a validator's, and
/// with what power, is the verifier's to know.
pub fn verify(bytes: &[u8], key: &Key, signature: &[u8; 64]) -> Result<Pass, PassError> {
    let pass = Pass::from_bytes(bytes)?;
    VerifyingKey::from_bytes(key)
        .and_then(|v| v.verify_strict(&digest(bytes), &Signature::from_bytes(signature)))
        .map_err(|_| PassError::Signature)?;
    Ok(pass)
}

/// The bytes not yet read.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], PassError> {
        if self.0.len() < n {
            return Err(PassError::Malformed);
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }

    fn u64(&mut self) -> Result<u64, PassError> {
        let mut le = [0u8; 8];
        le.copy_from_slice(self.take(8)?);
        Ok(u64::from_le_bytes(le))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn sample() -> Pass {
        Pass {
            chain_id: "edet-test".into(),
            member: 7,
            keys: vec![[1u8; 32], [2u8; 32]],
            read_epoch: 40,
            good_until: 43,
            top: 12_000,
            ceiling: 20_000,
        }
    }

    /// **What parses writes back to the same bytes, and a signature binds
    /// every byte.**
    ///
    /// Mutation that bites: skip the order check on the keys in
    /// `Pass::from_bytes`; the same keys in the other order parse, and one
    /// pass has two encodings.
    #[test]
    fn a_pass_has_one_encoding_and_its_signature_binds_every_byte() {
        let pass = sample();
        let bytes = pass.to_bytes();
        assert_eq!(Pass::from_bytes(&bytes), Ok(pass.clone()));
        let signer = SigningKey::from_bytes(&[3u8; 32]);
        let key = signer.verifying_key().to_bytes();
        let sig = signer.sign(&digest(&bytes)).to_bytes();
        assert_eq!(verify(&bytes, &key, &sig), Ok(pass.clone()));
        for i in 0..bytes.len() {
            let mut flipped = bytes.clone();
            flipped[i] ^= 1;
            assert!(verify(&flipped, &key, &sig).is_err(), "byte {i} flipped");
        }

        let mut swapped = pass.clone();
        swapped.keys.reverse();
        assert_eq!(Pass::from_bytes(&swapped.to_bytes()), Err(PassError::Keys), "keys out of order");
        let mut twice = pass.clone();
        twice.keys = vec![[1u8; 32], [1u8; 32]];
        assert_eq!(Pass::from_bytes(&twice.to_bytes()), Err(PassError::Keys), "a key twice");
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert_eq!(Pass::from_bytes(&trailing), Err(PassError::Malformed));
        assert_eq!(Pass::from_bytes(&bytes[..bytes.len() - 1]), Err(PassError::Malformed));
        let mut long = pass.clone();
        long.good_until = long.read_epoch + k::MAX_PASS_LIFE_EPOCHS + 1;
        assert_eq!(Pass::from_bytes(&long.to_bytes()), Err(PassError::Life), "past the kernel's life");
        let mut above = pass;
        above.top = above.ceiling + 1;
        assert_eq!(Pass::from_bytes(&above.to_bytes()), Err(PassError::Count), "a top above the ceiling");
    }
}
