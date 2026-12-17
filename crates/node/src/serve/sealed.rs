//! **The sealed envelope: the one place its format is named on the node.**
//!
//! A read that carries a verified viewer credential is answered SEALED to the
//! key that signed it (`http::seal_answer`), whatever the body is; an anonymous
//! read is answered in the clear. The rule needs no judgement per endpoint, and
//! the body of every signed answer is ciphertext whether the viewer is a party
//! or not; the status and the length stay in the clear (`http::seal_answer`
//! says what that leaves). A submission travels the other way,
//! sealed by the wallet to the consensus key of the validator whose node it
//! posts to (`open`, reached through `Node::agreement`).
//!
//! The format, `edet-sealed-v1`, is this file and `ui/wallet/src/lib/sealed.ts`,
//! held together by generated vectors (`just attest-fixture-check`, which runs
//! `examples/attest_fixture.rs`), the way `edet_state::codec` names the
//! consensus encoding:
//!
//! - **Key agreement is X25519 on the recipient's Ed25519 key.** Its X25519
//!   public key is the Montgomery form of its Ed25519 verifying key, and its
//!   X25519 secret the clamped first half of SHA-512 of its Ed25519 seed
//!   (`SigningKey::to_scalar_bytes`), so a member and a validator are sealed
//!   to with the keys the ledger already names and hold no second key. Using
//!   one key pair for Ed25519 signatures and an X25519 KEM is jointly secure
//!   (Thormarker, "On using the same key pair for Ed25519 and an X25519 based
//!   KEM", IACR ePrint 2021/509), and every message either key signs carries
//!   a domain tag of its own. The sender draws a fresh ephemeral X25519 key
//!   pair for each envelope.
//! - **The key** is HKDF-SHA256 over the shared secret, salt
//!   `epk ‖ recipient X25519 key`, info `edet-sealed-v1 ‖ chain id`, 32 bytes.
//! - **The cipher** is XChaCha20-Poly1305 with a random 24-byte nonce, and the
//!   associated data `edet-sealed-v1 ‖ recipient Ed25519 key ‖ chain id`, so an
//!   envelope is bound to one recipient on one ledger.
//! - **The envelope** is the JSON object
//!   `{"sealed":"v1","to":<recipient Ed25519 key>,"epk":…,"nonce":…,"box":…}`,
//!   every value lowercase hex, `box` the ciphertext with its tag, served with
//!   `x-edet-sealed: v1`.
//!
//! A key whose exchange is not contributory (a small-order point) is refused:
//! an envelope to it would open for anybody.
//!
//! **A JSON body is padded before it is sealed** (`pad_json`): the envelope is
//! hex of the box, so its length is the body's, to the byte, and an observer of
//! the wire read from it that a member's queue was empty or not, that a scanned
//! address was a member's, that a draft passed. The plaintext gains trailing
//! spaces up to the next power of two, with a floor (`PAD_FLOOR`) above the
//! sizes those answers come in. The padding is whitespace after the document,
//! which every JSON reader skips, so it is no part of the format: nothing signs
//! the padded bytes (a credential signs the envelope, an attestation the
//! envelope as served), and a reader that predates it opens the same answer.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use ed25519_dalek::{SigningKey, VerifyingKey};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use x25519_dalek::{PublicKey, StaticSecret};

use edet_state::types::Key;

/// The header that says a body is a sealed envelope, on an answer or a
/// submission.
pub const SEALED_HEADER: &str = "x-edet-sealed";
/// The one version there is, both as the header's value and the envelope's
/// `sealed` field.
pub const SEALED_VERSION: &str = "v1";
/// Separates this format's key derivation and associated data from every
/// other use of the same keys.
pub const SEALED_DOMAIN: &[u8] = b"edet-sealed-v1";

/// **The smallest a padded body is**, in bytes of plaintext: the smallest
/// power of two that brings the small answers the wire told apart by length
/// to one size. A member's queue is 28 bytes empty and 403 more a draft (one
/// draft, 431), a lookup 15 bytes for nobody and 67 for a member, a dry run
/// about 100 either way: 512 hides each, and the queue it hides is the one a
/// wallet reads at every poll, so the floor is what that poll weighs. Above
/// it a body is only as private as its power of two is wide: a second draft
/// moves the queue to 1,024, and a member's own record (948 bytes bare, 344
/// more each open contract) tells none from one to three, and those from a
/// fourth (`a_padded_answer_hides_what_its_length_said`).
pub const PAD_FLOOR: usize = 512;

/// **The length a body of `len` bytes is padded to**: the next power of two,
/// and never under `PAD_FLOOR`.
pub fn padded_len(len: usize) -> usize {
    len.max(PAD_FLOOR).next_power_of_two()
}

/// `body`, a JSON document, followed by the spaces that bring it to
/// `padded_len`. Whitespace after a document is no part of it: `serde_json`,
/// `JSON.parse` and every other reader of a body take it as it was.
pub fn pad_json(mut body: Vec<u8>) -> Vec<u8> {
    body.resize(padded_len(body.len()), b' ');
    body
}

/// The envelope on the wire. Field order is the serialisation order, which the
/// wallet's vectors pin byte for byte.
#[derive(Debug, Serialize, Deserialize)]
pub struct Envelope {
    pub sealed: String,
    pub to: String,
    pub epk: String,
    pub nonce: String,
    #[serde(rename = "box")]
    pub ciphertext: String,
}

/// Why an envelope could not be made or opened.
#[derive(Debug, PartialEq, Eq)]
pub enum SealError {
    /// The recipient key is not a point, or its exchange is not contributory.
    BadKey,
    /// Not an envelope of this version, or a field of the wrong length.
    Malformed,
    /// Addressed to a key the opener does not hold.
    NotMine,
    /// The tag does not verify: tampered, another chain, another recipient.
    Unopenable,
    /// The OS CSPRNG is unavailable.
    Rng,
}

/// The recipient's half of the exchange, as a node holds it: given the key an
/// envelope is addressed to and its `epk`, the shared secret, or `None` where
/// the node holds no such key. Set once by `engine_node` over its key ring
/// (`KeyRing::agree`), so a validator opens a submission sealed to its
/// consensus key without the secret ever leaving the ring; a node with none
/// opens nothing.
pub type Agreement = Box<dyn Fn(&Key, &[u8; 32]) -> Option<[u8; 32]> + Send + Sync>;

/// The recipient's X25519 public key: the Montgomery form of its Ed25519 key.
pub fn x25519_public(to: &Key) -> Result<[u8; 32], SealError> {
    let vk = VerifyingKey::from_bytes(to).map_err(|_| SealError::BadKey)?;
    Ok(vk.to_montgomery().to_bytes())
}

/// The X25519 secret that belongs with `sk`'s verifying key.
pub fn x25519_secret(sk: &SigningKey) -> StaticSecret {
    StaticSecret::from(sk.to_scalar_bytes())
}

/// The shared secret `sk` agrees with the sender of `epk`, or `None` where the
/// exchange is not contributory (an `epk` of small order, which would make the
/// key anybody's).
pub fn agree(sk: &SigningKey, epk: &[u8; 32]) -> Option<[u8; 32]> {
    let shared = x25519_secret(sk).diffie_hellman(&PublicKey::from(*epk));
    shared.was_contributory().then(|| shared.to_bytes())
}

fn cipher(shared: &[u8; 32], epk: &[u8; 32], to_x: &[u8; 32], chain_id: &str) -> XChaCha20Poly1305 {
    let mut salt = [0u8; 64];
    salt[..32].copy_from_slice(epk);
    salt[32..].copy_from_slice(to_x);
    let mut info = SEALED_DOMAIN.to_vec();
    info.extend_from_slice(chain_id.as_bytes());
    let mut key = [0u8; 32];
    Hkdf::<Sha256>::new(Some(&salt), shared)
        .expand(&info, &mut key)
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    XChaCha20Poly1305::new(&key.into())
}

fn associated(to: &Key, chain_id: &str) -> Vec<u8> {
    let mut aad = SEALED_DOMAIN.to_vec();
    aad.extend_from_slice(to);
    aad.extend_from_slice(chain_id.as_bytes());
    aad
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    unhex_vec(s)?.try_into().ok()
}

fn unhex_vec(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Seal `plaintext` to `to` on `chain_id`, with a fresh ephemeral key and
/// nonce from the OS CSPRNG. The only sealing a live path runs.
pub fn seal(chain_id: &str, to: &Key, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
    let mut eph = [0u8; 32];
    let mut nonce = [0u8; 24];
    getrandom::getrandom(&mut eph).map_err(|_| SealError::Rng)?;
    getrandom::getrandom(&mut nonce).map_err(|_| SealError::Rng)?;
    seal_with(chain_id, to, plaintext, eph, nonce)
}

/// `seal` with the ephemeral secret and the nonce given, for the vectors that
/// pin the format (`examples/attest_fixture.rs`, the tests here). Reusing
/// either on a live path would let a reader of two envelopes relate them.
pub fn seal_with(
    chain_id: &str,
    to: &Key,
    plaintext: &[u8],
    eph: [u8; 32],
    nonce: [u8; 24],
) -> Result<Vec<u8>, SealError> {
    let to_x = x25519_public(to)?;
    let eph = StaticSecret::from(eph);
    let epk = PublicKey::from(&eph).to_bytes();
    let shared = eph.diffie_hellman(&PublicKey::from(to_x));
    if !shared.was_contributory() {
        return Err(SealError::BadKey);
    }
    let ciphertext = cipher(shared.as_bytes(), &epk, &to_x, chain_id)
        .encrypt(XNonce::from_slice(&nonce), Payload { msg: plaintext, aad: &associated(to, chain_id) })
        // Only a message past the cipher's length limit, which no body under
        // the node's limits approaches.
        .map_err(|_| SealError::Malformed)?;
    let envelope = Envelope {
        sealed: SEALED_VERSION.to_string(),
        to: hex(to),
        epk: hex(&epk),
        nonce: hex(&nonce),
        ciphertext: hex(&ciphertext),
    };
    Ok(serde_json::to_vec(&envelope).expect("an envelope of strings always serialises"))
}

/// Open an envelope on `chain_id`. `agreement` is the recipient's half of the
/// exchange: given the key the envelope names and its `epk`, the shared
/// secret, or `None` where the opener holds no such key — so a validator's
/// consensus secret never leaves its key ring.
pub fn open(
    chain_id: &str,
    bytes: &[u8],
    agreement: impl Fn(&Key, &[u8; 32]) -> Option<[u8; 32]>,
) -> Result<Vec<u8>, SealError> {
    let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| SealError::Malformed)?;
    if envelope.sealed != SEALED_VERSION {
        return Err(SealError::Malformed);
    }
    let to: Key = unhex(&envelope.to).ok_or(SealError::Malformed)?;
    let epk: [u8; 32] = unhex(&envelope.epk).ok_or(SealError::Malformed)?;
    let nonce: [u8; 24] = unhex(&envelope.nonce).ok_or(SealError::Malformed)?;
    let ciphertext = unhex_vec(&envelope.ciphertext).ok_or(SealError::Malformed)?;
    let to_x = x25519_public(&to)?;
    let shared = agreement(&to, &epk).ok_or(SealError::NotMine)?;
    cipher(&shared, &epk, &to_x, chain_id)
        .decrypt(XNonce::from_slice(&nonce), Payload { msg: &ciphertext, aad: &associated(&to, chain_id) })
        .map_err(|_| SealError::Unopenable)
}

/// `open` for the holder of `sk`: the opener of a test, and of a validator's
/// key ring for each key it holds.
pub fn open_with(chain_id: &str, bytes: &[u8], sk: &SigningKey) -> Result<Vec<u8>, SealError> {
    let mine = sk.verifying_key().to_bytes();
    open(chain_id, bytes, |to, epk| if *to == mine { agree(sk, epk) } else { None })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHAIN: &str = "edet-sealed-test";

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    /// **The two halves of the X25519 key are the Ed25519 key's**: the public
    /// one its Montgomery form, the secret one the clamped first half of
    /// SHA-512 of its seed. If they disagreed, nothing sealed to a member would
    /// open with the key it signs with.
    ///
    /// Mutation that bites: take the X25519 secret from the seed itself; the
    /// public halves no longer match.
    #[test]
    fn the_x25519_key_is_the_montgomery_form_of_the_ed25519_key_on_both_halves() {
        for seed in [1u8, 7, 42, 255] {
            let sk = key(seed);
            let from_secret = PublicKey::from(&x25519_secret(&sk)).to_bytes();
            assert_eq!(from_secret, x25519_public(&sk.verifying_key().to_bytes()).expect("a point"));
        }
    }

    /// Mutation that bites: drop the recipient check from `open_with`'s
    /// agreement; another key's DH then reaches the cipher and fails as
    /// `Unopenable` rather than `NotMine`.
    #[test]
    fn an_envelope_opens_for_its_recipient_and_nobody_else() {
        let to = key(7);
        let body = br#"{"id":0,"debt":120.5}"#;
        let env = seal(CHAIN, &to.verifying_key().to_bytes(), body).expect("seal");
        assert_eq!(open_with(CHAIN, &env, &to).expect("opens"), body.to_vec());
        assert_eq!(open_with(CHAIN, &env, &key(8)), Err(SealError::NotMine));
        let again = seal(CHAIN, &to.verifying_key().to_bytes(), body).expect("seal");
        assert_ne!(env, again, "a fresh ephemeral key and nonce per envelope");
        let text = String::from_utf8(env).expect("json");
        assert!(!text.contains("120.5"), "nothing of the body in the clear: {text}");
    }

    /// The key derivation and the associated data bind the chain and the
    /// recipient, and the tag every byte of the box.
    ///
    /// Mutation that bites: leave the chain out of `associated` AND the HKDF
    /// info; the envelope opens on another chain.
    #[test]
    fn an_envelope_is_bound_to_its_chain_its_recipient_and_its_bytes() {
        let to = key(7);
        let env = seal(CHAIN, &to.verifying_key().to_bytes(), b"{}").expect("seal");
        assert_eq!(open_with("edet-other", &env, &to), Err(SealError::Unopenable));

        let mut parsed: Envelope = serde_json::from_slice(&env).expect("envelope");
        let flipped = if parsed.ciphertext.ends_with('0') { '1' } else { '0' };
        parsed.ciphertext.pop();
        parsed.ciphertext.push(flipped);
        let tampered = serde_json::to_vec(&parsed).expect("json");
        assert_eq!(open_with(CHAIN, &tampered, &to), Err(SealError::Unopenable));

        // Readdressed to another member, the box does not open for that one
        // either: the recipient is in the associated data and the salt.
        let other = key(8);
        let mut readdressed: Envelope = serde_json::from_slice(&env).expect("envelope");
        readdressed.to = hex(&other.verifying_key().to_bytes());
        let readdressed = serde_json::to_vec(&readdressed).expect("json");
        assert_eq!(open_with(CHAIN, &readdressed, &other), Err(SealError::Unopenable));

        assert_eq!(open_with(CHAIN, b"{\"sealed\":\"v2\"}", &to), Err(SealError::Malformed));
        assert_eq!(open_with(CHAIN, b"not json", &to), Err(SealError::Malformed));
    }

    /// **The padding rule, case by case**: the next power of two over the
    /// floor, which the wallet's `paddedLength` is held to by the same table
    /// (`sealed.test.ts`); a padded document is the same document, and the
    /// envelope of a padded body is as long as any other of its size class.
    ///
    /// Mutation that bites: take the floor out of `padded_len`, or pad with a
    /// byte JSON does not skip.
    #[test]
    fn a_body_is_padded_to_a_power_of_two_over_a_floor_and_is_the_same_document() {
        for (len, padded) in
            [(0, 512), (1, 512), (28, 512), (512, 512), (513, 1024), (2049, 4096), (5000, 8192), (70_000, 131_072)]
        {
            assert_eq!(padded_len(len), padded, "{len}");
        }
        let body = br#"{"awaiting_me":[],"mine":[]}"#.to_vec();
        let padded = pad_json(body.clone());
        assert_eq!(padded.len(), PAD_FLOOR);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&padded).expect("a padded document parses"),
            serde_json::from_slice::<serde_json::Value>(&body).expect("and so does the bare one")
        );
        let to = key(7).verifying_key().to_bytes();
        let short = seal(CHAIN, &to, &pad_json(b"{}".to_vec())).expect("seal");
        let longer = seal(CHAIN, &to, &pad_json(vec![b' '; 400].into_iter().chain(*b"[]").collect())).expect("seal");
        assert_eq!(short.len(), longer.len(), "two answers of one size class weigh the same on the wire");
        let opened = open_with(CHAIN, &longer, &key(7)).expect("opens");
        assert_eq!(opened.len(), PAD_FLOOR);
    }

    /// A key of small order has no contributory exchange: an envelope to it
    /// would open for anybody, so none is made.
    #[test]
    fn a_small_order_key_is_never_sealed_to() {
        let mut identity = [0u8; 32];
        identity[0] = 1;
        assert_eq!(seal(CHAIN, &identity, b"{}"), Err(SealError::BadKey));
    }

    /// **The format, byte for byte.** The wallet's side is pinned to this file
    /// by generated vectors (`examples/attest_fixture.rs`), and a regenerated
    /// fixture follows whatever this file does; this literal is what notices a
    /// change to the format itself.
    ///
    /// Mutation that bites: any change to the key derivation, the associated
    /// data, the cipher or the envelope's field order.
    #[test]
    fn the_envelope_is_pinned_byte_for_byte() {
        let to = key(7).verifying_key().to_bytes();
        let env = seal_with(CHAIN, &to, br#"{"debt":1}"#, [0x11; 32], [0x22; 24]).expect("seal");
        assert_eq!(String::from_utf8(env).expect("json"), PINNED);
    }

    const PINNED: &str = concat!(
        r#"{"sealed":"v1","to":"ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c","#,
        r#""epk":"7b4e909bbe7ffe44c465a220037d608ee35897d31ef972f07f74892cb0f73f13","#,
        r#""nonce":"222222222222222222222222222222222222222222222222","#,
        r#""box":"58822492d6f15352d8c2bba4b01d5c7149506b5b4e1209509158"}"#
    );
}
