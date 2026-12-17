//! **What a validator's node signs about what it answers**, and the one
//! fingerprint a wallet anchors the validator set on.
//!
//! A read is one node's word, and comparing state roots across nodes cannot
//! catch a node that reports the true root beside a row of its own. So every
//! validator's node signs its answer, when asked, with the consensus key the
//! ledger names for it, and a wallet believes a figure when validators
//! holding more than a third of the voting power signed the same one
//! (`ui/wallet/src/lib/attest.ts`). That is the chain's own safety assumption:
//! fewer than a third byzantine means any group above a third holds an honest
//! validator, and the liars below it cannot assemble a false figure.
//!
//! The digest is laid out like `engine_context::sign_bytes`: a domain tag no
//! vote, proposal or transaction digest shares, the chain id length-prefixed,
//! then every variable-length field length-prefixed, integers little-endian.
//! The tag is what keeps a signature over an answer from ever verifying as a
//! vote, and the nonce — sixteen bytes the wallet chose for this request — is
//! what keeps an honest answer from being replayed later to pass off a row as
//! it stood before the buyer defaulted.
//!
//! The wallet reimplements both functions; `just attest-fixture-check` holds
//! the two together with vectors generated from this file.
//!
//! **A recovery assent is laid out the same way and signed by a MEMBER key**
//! (`recovery_digest`): a seed member's wallet signs the new chain's founding
//! over the old chain's last certified state, and the tool that writes the
//! recovered genesis and every node that boots it verify the signature
//! (`recovery`). The two codes that carry a request to a wallet and its
//! assent back are named here too, beside the digest they carry the fields
//! of, and built without the engine.

use crate::block::sha256;
use edet_state::attest::push_len_prefixed;

pub use edet_state::attest::{attest_digest, set_fingerprint, ATTEST_DOMAIN, VALSET_DOMAIN};

/// The request header carrying the wallet's nonce: 32 hex characters. A node
/// signs only when asked, so an ordinary read costs nothing.
pub const NONCE_HEADER: &str = "x-edet-attest-nonce";
/// The response header: `<height>.<consensus key hex>.<signature hex>`.
pub const ATTEST_HEADER: &str = "x-edet-attest";

/// How the HTTP layer asks for a signature without naming the consensus
/// engine: given the STATE height an answer was read at and its digest, the
/// consensus key the ledger names for this validator and its signature, or
/// `None` where it names none this node holds (a follower, a key not staged).
/// Set once by `engine_node` over its `KeyRing`; a node without one signs
/// nothing.
pub type Attestor = Box<dyn Fn(u64, &[u8; 32]) -> Option<([u8; 32], [u8; 64])> + Send + Sync>;

/// **Does this node hold the consensus key a credential names?** A viewer
/// credential is signed for one node (`serve::viewer_auth_message_for`), and
/// the node takes it only if its key ring holds the key it names: the key it
/// attests under now or a staged or retired one still in the ring, which a
/// wallet may have learnt from an attestation before a rotation. Set once by
/// `engine_node` over its `KeyRing`; a node without one holds no key, and
/// refuses every credential that names one.
pub type HoldsKey = Box<dyn Fn(&[u8; 32]) -> bool + Send + Sync>;

/// **The response header carrying a corridor view's attestations under the
/// other consensus keys this validator holds**: `<height>.<key hex>.<signature
/// hex>` entries joined by `,`, over the same digest `ATTEST_HEADER` signs.
///
/// A validator that rotated its consensus key (`Tx::SetConsensusKey`) signs
/// under the new key from the height the ledger names it, and a partner's
/// ledger counts evidence against the set it RECORDS, which names the old key
/// until a set update lands; that update needs more than two thirds of the
/// recorded set, so a validator holding a third or more could never be
/// followed through its own rotation. Signing under the key it rotated from
/// as well, while its ring holds it, keeps it counted: the old key vouches for
/// the same validator's word, and whoever else holds it could sign anything
/// with it already. Served on the views a partner reads (`partner_reads`)
/// only; a wallet reads `ATTEST_HEADER`.
pub const PRIOR_HEADER: &str = "x-edet-attest-prior";

/// The most entries `PRIOR_HEADER` carries, and a reader parses: a ring holds
/// the key it booted with and the one staged for a rotation.
pub const MAX_PRIOR: usize = 4;

/// The other keys' signatures over an answer's digest at a state height
/// (`PRIOR_HEADER`), from the same ring as the `Attestor`; empty where it holds
/// no other key.
pub type PriorAttestor = Box<dyn Fn(u64, &[u8; 32]) -> Vec<([u8; 32], [u8; 64])> + Send + Sync>;

/// **How a corridor service signs its reads of a partner**: given the bytes
/// of a viewer credential (`serve::viewer_auth_message`), the consensus key
/// the ledger names for this validator at the height it is signed at, read
/// then and not at the poll, and its signature, or `None` where it names none
/// this node holds. The partner serves its corridor views to the validators
/// of the set it records for this chain (`serve::auth::CorridorReader`), so
/// the reader signs as one. Set once by `engine_node` over its `KeyRing`,
/// which signs nothing but a credential's bytes with it (`KeyRing::sign_read`).
pub type ReadSigner = Box<dyn Fn(&[u8]) -> Option<([u8; 32], [u8; 64])> + Send + Sync>;

/// The views a corridor partner's ledger reads, which carry `PRIOR_HEADER`: the
/// validator set, the unit and the corridor views.
pub fn partner_reads(path: &str) -> bool {
    path == edet_state::corridor::VALIDATORS_PATH || path.starts_with("/corridor/")
}

/// A nonce off the wire: exactly 32 hex characters, or nothing.
pub fn parse_nonce(hex: &str) -> Option<[u8; 16]> {
    unhex(hex)
}

/// Separates a recovery assent from every other message a member key signs,
/// a transaction's digest (`block::TX_DOMAIN`) and a viewer credential, and
/// from what a consensus key signs.
pub const RECOVERY_DOMAIN: &[u8] = b"edet-recovery-v1";

/// **What a seed member signs to found a chain from another's last certified
/// state**: that chain `from_chain_id`, at `height`, stood at `app_hash`
/// (what `/head` serves on a node at that height), and that member `member`
/// assents to chain `to_chain_id` under the validator set `fingerprint` names
/// (`set_fingerprint`, the one `genesis init` prints), dated `day` (the
/// kernel's calendar day, `kernel::constants::epoch_at`). Laid out like
/// `attest_digest`; the signature is Ed25519 over these 32 bytes with the
/// member's own key, as a transaction's is (`block::sign_tx`). Every field is
/// inside it, so an assent counts for one recovery of one state and nothing
/// else, and the day is what the standstill that lowers the bar is read from.
pub fn recovery_digest(
    from_chain_id: &str,
    height: u64,
    app_hash: &[u8; 32],
    to_chain_id: &str,
    fingerprint: &[u8; 32],
    day: u64,
    member: u64,
) -> [u8; 32] {
    let mut bytes = Vec::with_capacity(RECOVERY_DOMAIN.len() + from_chain_id.len() + to_chain_id.len() + 112);
    bytes.extend_from_slice(RECOVERY_DOMAIN);
    push_len_prefixed(&mut bytes, from_chain_id.as_bytes());
    bytes.extend_from_slice(&height.to_le_bytes());
    bytes.extend_from_slice(app_hash);
    push_len_prefixed(&mut bytes, to_chain_id.as_bytes());
    bytes.extend_from_slice(fingerprint);
    bytes.extend_from_slice(&day.to_le_bytes());
    bytes.extend_from_slice(&member.to_le_bytes());
    sha256(&bytes)
}

/// The scheme of a recovery request: what the author of a recovered genesis
/// hands every seed member, out of band, for its wallet to show and sign.
pub const RECOVERY_REQUEST_SCHEME: &str = "edet://recovery?";
/// The scheme of a recovery assent: what a wallet hands back.
pub const RECOVERY_ASSENT_SCHEME: &str = "edet://recovery-assent?";

/// **A recovery as a member's wallet is asked to sign it**: every field of
/// `recovery_digest` but the member, which is the wallet's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryRequest {
    /// The chain whose last certified state the recovery copies.
    pub from_chain_id: String,
    /// The height of that state: the last block the old set certified.
    pub height: u64,
    /// The state's commitment at that height, as `/head` serves it.
    pub app_hash: [u8; 32],
    /// The chain the recovery founds.
    pub to_chain_id: String,
    /// The new validator set's fingerprint (`set_fingerprint`).
    pub fingerprint: [u8; 32],
    /// The new validator set itself, each consensus key with its power,
    /// sorted by key: what the code carries so a seed member's wallet shows
    /// who the set gives the power to and recomputes the fingerprint from it.
    /// The digest binds the fingerprint, never this list
    /// (`recovery_digest`), so a request is read only where the two agree.
    pub set: Vec<([u8; 32], u64)>,
    /// The calendar day the recovery is dated (`kernel::constants::epoch_at`).
    pub day: u64,
}

impl RecoveryRequest {
    /// What member `member` signs to assent to this recovery.
    pub fn digest(&self, member: u64) -> [u8; 32] {
        recovery_digest(
            &self.from_chain_id,
            self.height,
            &self.app_hash,
            &self.to_chain_id,
            &self.fingerprint,
            self.day,
            member,
        )
    }
}

/// **One seed member's assent, as its wallet hands it back**: who, with which
/// of its member keys, the signature over `RecoveryRequest::digest`, and the
/// chain it assents to found, so an assent for another recovery is named as
/// that before its signature is checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryAssent {
    /// The member the assent is for.
    pub member: u64,
    /// The member key that signed: one of the member's own keys.
    pub key: [u8; 32],
    /// Ed25519 over the request's digest for this member.
    pub signature: [u8; 64],
    /// The chain the recovery founds.
    pub to_chain_id: String,
}

/// The request as text: `edet://recovery?f=<from chain id>&h=<height>&a=<app
/// hash hex>&t=<to chain id>&v=<set fingerprint hex>&d=<day>&s=<the set,
/// encode_recovery_set>`, the query encoded as a browser's `URLSearchParams`
/// encodes it, which is how the wallet reads it back, as it reads a network
/// code.
pub fn recovery_request_code(request: &RecoveryRequest) -> String {
    format!(
        "{RECOVERY_REQUEST_SCHEME}f={}&h={}&a={}&t={}&v={}&d={}&s={}",
        form_encode(&request.from_chain_id),
        request.height,
        hex(&request.app_hash),
        form_encode(&request.to_chain_id),
        hex(&request.fingerprint),
        request.day,
        encode_recovery_set(&request.set)
    )
}

/// A request read back, or `None` for anything else: another scheme, a field
/// missing or given twice, a hash or fingerprint that is not 64 hex
/// characters, a height or day that is not a decimal number, an empty chain
/// id, a set `decode_recovery_set` does not read, or **a set that does not
/// hash to the fingerprint the code names** (the fingerprint is what an
/// assent signs). All or nothing, as a network code is read: a half-read
/// request is one nobody wrote.
pub fn parse_recovery_request(text: &str) -> Option<RecoveryRequest> {
    let q = query(text, RECOVERY_REQUEST_SCHEME, &["f", "h", "a", "t", "v", "d", "s"])?;
    let request = RecoveryRequest {
        from_chain_id: chain_id(&q[0])?,
        height: decimal(&q[1])?,
        app_hash: unhex(&q[2])?,
        to_chain_id: chain_id(&q[3])?,
        fingerprint: unhex(&q[4])?,
        day: decimal(&q[5])?,
        set: decode_recovery_set(&q[6])?,
    };
    (set_fingerprint(&request.set) == request.fingerprint).then_some(request)
}

/// **The most validators a request's set may name and still travel as one QR
/// a member's wallet scans**: measured on the longest request (chain ids at
/// the wallet's 64 characters, the largest height and day), every power at
/// the ledger's ceiling, drawn at error-correction level L and photographed
/// as the wallet's decoder probes photograph a code
/// (`ui/wallet/src/lib/__tests__/qr-decode.test.ts`, which pins it; the
/// wallet's `recovery.ts::RECOVERY_QR_VALIDATORS` is held to this one by the
/// attestation fixture). Above it the request is pasted, never split.
pub const RECOVERY_QR_VALIDATORS: usize = 51;

/// The largest power a request's set carries: what a double holds exactly,
/// so the wallet reads every power the node writes. The ledger's own ceiling
/// (`kernel::constants::MAX_VALIDATOR_POWER`) is far below it.
pub const MAX_RECOVERY_SET_POWER: u64 = (1 << 53) - 1;

/// **The new set as a request code carries it** (`s=`): each validator, in
/// ascending order of its consensus key, as the key's 32 bytes and then its
/// power as unsigned LEB128 (seven bits a byte, low first, the high bit set on
/// every byte but the last), the whole in base64url (RFC 4648, section 5)
/// without padding. Compact because a code travels as one QR where it fits:
/// a validator costs 44 characters where hex would take 66. The wallet writes
/// it byte for byte the same (`recovery.ts::encodeRecoverySet`).
pub fn encode_recovery_set(set: &[([u8; 32], u64)]) -> String {
    let mut sorted: Vec<&([u8; 32], u64)> = set.iter().collect();
    sorted.sort_by_key(|(key, _)| *key);
    let mut bytes = Vec::with_capacity(sorted.len() * 34);
    for (key, power) in sorted {
        bytes.extend_from_slice(key);
        let mut p = *power;
        while p >= 0x80 {
            bytes.push((p & 0x7f) as u8 | 0x80);
            p >>= 7;
        }
        bytes.push(p as u8);
    }
    base64url(&bytes)
}

/// `encode_recovery_set` read back, or `None` for anything it would not have
/// written: an entry cut short, a power of nothing, past
/// `MAX_RECOVERY_SET_POWER` or not in its shortest form, keys not strictly
/// ascending (a key twice among them), no entry at all, or base64url that is
/// not the one spelling of its bytes. One set, one spelling.
pub fn decode_recovery_set(text: &str) -> Option<Vec<([u8; 32], u64)>> {
    let bytes = unbase64url(text)?;
    if bytes.is_empty() {
        return None;
    }
    let mut set: Vec<([u8; 32], u64)> = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let key: [u8; 32] = bytes.get(at..at + 32)?.try_into().ok()?;
        at += 32;
        let mut power: u64 = 0;
        for n in 0..8 {
            let b = *bytes.get(at)?;
            at += 1;
            power |= u64::from(b & 0x7f) << (7 * n);
            if b & 0x80 == 0 {
                if b == 0 && n > 0 {
                    return None;
                }
                break;
            }
            if n == 7 {
                return None;
            }
        }
        if power == 0 || power > MAX_RECOVERY_SET_POWER {
            return None;
        }
        if set.last().is_some_and(|(last, _)| *last >= key) {
            return None;
        }
        set.push((key, power));
    }
    Some(set)
}

const BASE64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// RFC 4648 base64url, no padding.
fn base64url(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for c in 0..chunk.len() + 1 {
            out.push(BASE64URL[((n >> (18 - 6 * c)) & 63) as usize] as char);
        }
    }
    out
}

/// `base64url` read back, or `None` for anything it would not have written:
/// a character outside the alphabet, padding, a length no byte count gives,
/// or bits past the last byte that are not zero.
fn unbase64url(text: &str) -> Option<Vec<u8>> {
    if text.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = BASE64URL.iter().position(|&a| a == c)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    (acc == 0).then_some(out)
}

/// The assent as text: `edet://recovery-assent?m=<member id>&k=<member key
/// hex>&s=<signature hex, 128 characters>&t=<to chain id>`.
pub fn recovery_assent_code(assent: &RecoveryAssent) -> String {
    format!(
        "{RECOVERY_ASSENT_SCHEME}m={}&k={}&s={}&t={}",
        assent.member,
        hex(&assent.key),
        hex(&assent.signature),
        form_encode(&assent.to_chain_id)
    )
}

/// An assent read back, or `None` for anything malformed, as
/// `parse_recovery_request` reads a request.
pub fn parse_recovery_assent(text: &str) -> Option<RecoveryAssent> {
    let q = query(text, RECOVERY_ASSENT_SCHEME, &["m", "k", "s", "t"])?;
    Some(RecoveryAssent {
        member: decimal(&q[0])?,
        key: unhex(&q[1])?,
        signature: unhex(&q[2])?,
        to_chain_id: chain_id(&q[3])?,
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Exactly `2 × N` hex digits, either case, or nothing (`from_str_radix`
/// alone takes a sign).
fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != 2 * N || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; N];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// Decimal digits and nothing else (`parse` alone takes a `+`).
fn decimal(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// A chain id: not empty, and nothing a screen cannot show.
fn chain_id(s: &str) -> Option<String> {
    (!s.is_empty() && !s.chars().any(char::is_control)).then(|| s.to_string())
}

/// `application/x-www-form-urlencoded`, as `URLSearchParams` writes it: the
/// unreserved bytes as they are, a space as `+`, every other byte `%XX`.
fn form_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The inverse of `form_encode`, refusing an escape that is not two hex
/// digits and bytes that are not UTF-8.
fn form_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                out.push(unhex::<1>(s.get(i + 1..i + 3)?)?[0]);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// The values of `keys`, in order, from a code of `scheme`: each present
/// exactly once, decoded; a key no field names is passed over.
fn query(text: &str, scheme: &str, keys: &[&str]) -> Option<Vec<String>> {
    let rest = text.trim().strip_prefix(scheme)?;
    let mut values: Vec<Option<String>> = vec![None; keys.len()];
    for pair in rest.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=')?;
        let k = form_decode(k)?;
        if let Some(slot) = keys.iter().position(|&want| want == k) {
            if values[slot].replace(form_decode(v)?).is_some() {
                return None;
            }
        }
    }
    values.into_iter().collect()
}

/// The most UTF-16 code units a wallet takes in a chain id
/// (`ui/wallet/src/lib/networks.ts::parseNetworkCode`).
pub const MAX_CHAIN_ID_UNITS: usize = 64;

/// **A chain id a wallet can declare**, refused by name where it cannot: not
/// empty, at most `MAX_CHAIN_ID_UNITS` UTF-16 code units, and no character
/// JavaScript's `\s` matches nor any below U+0020 — the wallet's grammar
/// (`networks.ts::parseNetworkCode`, `recovery.ts::chainIdOk`), which a
/// typed id is trimmed to before it is read. A chain founded on an id
/// outside it is one no member can name: every signature a wallet makes
/// binds another id, and the node refuses each. Asked by `genesis init` and
/// `genesis recover`, where an id is chosen.
pub fn declarable_chain_id(id: &str) -> Result<(), String> {
    // JavaScript's `\s`: its WhiteSpace (the Zs category, TAB, VT, FF and
    // U+FEFF) and its LineTerminator (LF, CR, U+2028, U+2029).
    let js_space = |c: char| {
        matches!(
            c,
            '\t' | '\n' | '\u{0b}' | '\u{0c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
                ..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
        )
    };
    if id.is_empty() {
        return Err("a chain id is not empty".into());
    }
    let units = id.encode_utf16().count();
    if units > MAX_CHAIN_ID_UNITS {
        return Err(format!(
            "chain id {id:?} is {units} UTF-16 code units long, and a wallet takes at most {MAX_CHAIN_ID_UNITS}: no \
             member could declare it"
        ));
    }
    if let Some(c) = id.chars().find(|&c| c < '\u{20}' || js_space(c)) {
        return Err(format!(
            "chain id {id:?} carries {c:?}, a space or a control character: a wallet trims what is typed and refuses \
             a code naming one, so no member could declare it and every signature it made would bind another id"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **The node's chain-id grammar is the wallet's**: the same cases
    /// `networks.ts::parseNetworkCode` takes and refuses, the length counted
    /// as JavaScript counts it.
    #[test]
    fn a_chain_id_is_declarable_exactly_where_a_wallet_takes_it() {
        for ok in ["edet-pisa", "edet-dev", "a", "é-coop", "社区-1", &"x".repeat(64), &"é".repeat(64), "edet\u{85}x"]
        {
            assert!(declarable_chain_id(ok).is_ok(), "{ok:?} is declarable");
        }
        // Four bytes, two UTF-16 units each: thirty-two of them are the most.
        assert!(declarable_chain_id(&"😀".repeat(32)).is_ok());
        for bad in [
            "",
            "edet-x ",
            " edet-x",
            "edet x",
            "edet-x\n",
            "edet\tx",
            "edet\u{7}x",
            "edet\u{a0}x",
            "edet\u{2028}x",
            "edet\u{3000}x",
            "edet\u{feff}x",
            &"x".repeat(65),
            &"😀".repeat(33),
        ] {
            assert!(declarable_chain_id(bad).is_err(), "{bad:?} is refused");
        }
    }

    #[test]
    fn every_field_moves_the_digest() {
        let n = [7u8; 16];
        let base = attest_digest("c", 5, "GET", "/member/2", &n, b"{}");
        assert_ne!(base, attest_digest("d", 5, "GET", "/member/2", &n, b"{}"), "chain");
        assert_ne!(base, attest_digest("c", 6, "GET", "/member/2", &n, b"{}"), "height");
        assert_ne!(base, attest_digest("c", 5, "GET", "/member/3", &n, b"{}"), "path");
        assert_ne!(base, attest_digest("c", 5, "GET", "/member/2", &[8u8; 16], b"{}"), "nonce");
        assert_ne!(base, attest_digest("c", 5, "GET", "/member/2", &n, b"{ }"), "body");
    }

    #[test]
    fn the_fingerprint_ignores_order_and_binds_power() {
        let a = ([1u8; 32], 10);
        let b = ([2u8; 32], 20);
        assert_eq!(set_fingerprint(&[a, b]), set_fingerprint(&[b, a]));
        assert_ne!(set_fingerprint(&[a, b]), set_fingerprint(&[a, ([2u8; 32], 21)]));
    }

    #[test]
    fn a_nonce_is_exactly_sixteen_bytes_of_hex() {
        assert_eq!(parse_nonce(&"0a".repeat(16)), Some([10u8; 16]));
        assert_eq!(parse_nonce(&"0a".repeat(15)), None);
        assert_eq!(parse_nonce(&"zz".repeat(16)), None);
        // `from_str_radix` alone takes a sign: a pair that is not two hex
        // digits is no byte, whichever way it reads.
        assert_eq!(parse_nonce(&format!("+a{}", "0a".repeat(15))), None, "a plus sign");
        assert_eq!(parse_nonce(&format!("{}+b", "0a".repeat(15))), None, "a plus sign at the end");
        assert_eq!(parse_nonce(&format!("{}-0", "0a".repeat(15))), None, "a minus sign");
        assert_eq!(parse_nonce(&"0A".repeat(16)), Some([10u8; 16]), "either case");
    }

    const FIXTURE: &str = "edet-fixture-chain";
    const FIXTURE_TO: &str = "edet-fixture-chain-2";

    /// One recovery vector: from chain, height, app hash, to chain, set
    /// fingerprint, day, member, and the digest they hash to.
    type RecoveryVector = (&'static str, u64, [u8; 32], &'static str, [u8; 32], u64, u64, &'static str);

    /// **The recovery digest is the bytes the wallet signs**, pinned with the
    /// vectors the wallet pins (`examples/attest_fixture.rs recovery`): the
    /// height, the member, and every field at its widest and at zero, and the
    /// signature of the first by the fixture signer.
    ///
    /// Mutation that bites: drop the length prefix of either chain id, or the
    /// member; the first vector moves.
    #[test]
    fn the_recovery_digest_is_pinned() {
        use ed25519_dalek::{Signer, SigningKey};
        let vectors: [RecoveryVector; 4] = [
            (
                FIXTURE,
                7,
                [0x11; 32],
                FIXTURE_TO,
                [0x22; 32],
                20734,
                3,
                "d1e52cce5ad266c076e8246d3226b3bcac874073d4941530ff6d90b81524e9df",
            ),
            (
                FIXTURE,
                8,
                [0x11; 32],
                FIXTURE_TO,
                [0x22; 32],
                20734,
                3,
                "2657095fedd81638efb881d6f5b02f81a9ecd1caea406bf7fa38ed0b60c6fcca",
            ),
            (
                FIXTURE,
                7,
                [0x11; 32],
                FIXTURE_TO,
                [0x22; 32],
                20734,
                4,
                "0f4c43001b789337e3dd37272a59405817c58114b2e0a883640877ca78b0c8ce",
            ),
            (
                "x",
                1 << 40,
                [0xa5; 32],
                "y",
                [0x5a; 32],
                0,
                0,
                "068dd020781c452a60e2f10816cb2aa37de3b703f4745f1db51a81cbf574333e",
            ),
        ];
        for (from, height, app_hash, to, fingerprint, day, member, want) in vectors {
            let digest = recovery_digest(from, height, &app_hash, to, &fingerprint, day, member);
            assert_eq!(hex(&digest), want, "{from} {height} {to} {day} {member}");
        }
        let signer = SigningKey::from_bytes(&[7u8; 32]);
        assert_eq!(
            hex(&signer.verifying_key().to_bytes()),
            "ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c"
        );
        let first = recovery_digest(FIXTURE, 7, &[0x11; 32], FIXTURE_TO, &[0x22; 32], 20734, 3);
        assert_eq!(
            hex(&signer.sign(&first).to_bytes()),
            "013392a650effb7a5a904f589ce45e934b3d948a45eae5138d6bb038ae1ecadf\
             fb8d06bb73bdfd9db6fad51cdf4afb7753afadc72f54c658d3383c823fac4c03"
        );
    }

    /// A set whose powers take one, two and three LEB128 bytes.
    fn request_set() -> Vec<([u8; 32], u64)> {
        vec![([0x11; 32], 1), ([0x22; 32], 300), ([0x33; 32], 1_000_000)]
    }

    fn request() -> RecoveryRequest {
        let set = request_set();
        RecoveryRequest {
            // Every byte a query must escape, and one it writes as `+`.
            from_chain_id: "edet old & co=1?/é".into(),
            height: 1 << 40,
            app_hash: [0xab; 32],
            to_chain_id: "edet-refound+2".into(),
            fingerprint: set_fingerprint(&set),
            set,
            day: 20734,
        }
    }

    /// **The set a request carries is read back as it was written, in one
    /// spelling only, and only where it hashes to the code's fingerprint.**
    /// The wallet shows the set and signs the fingerprint, so a code whose
    /// set and fingerprint differ is one nobody may sign.
    ///
    /// Mutations that bite: drop the fingerprint comparison from
    /// `parse_recovery_request` (the swapped set reads); accept a non-minimal
    /// power or keys out of order in `decode_recovery_set`.
    #[test]
    fn a_request_carries_its_set_and_is_read_only_where_the_set_hashes_to_its_fingerprint() {
        let set = request_set();
        let encoded = encode_recovery_set(&set);
        assert_eq!(decode_recovery_set(&encoded), Some(set.clone()));
        // Written sorted whatever order it is handed in.
        let mut shuffled = set.clone();
        shuffled.reverse();
        assert_eq!(encode_recovery_set(&shuffled), encoded);
        // 32 + 1, 32 + 2, 32 + 3 bytes: 102 bytes, 136 characters.
        assert_eq!(encoded.len(), 136, "{encoded}");

        let code = recovery_request_code(&request());
        assert!(code.ends_with(&format!("&s={encoded}")), "{code}");
        assert_eq!(parse_recovery_request(&code), Some(request()));
        // Another set under the same fingerprint: refused.
        let other = encode_recovery_set(&[([0x11; 32], 1), ([0x22; 32], 300), ([0x44; 32], 1_000_000)]);
        assert_eq!(
            parse_recovery_request(&code.replace(&encoded, &other)),
            None,
            "a set its fingerprint does not name"
        );
        assert_eq!(parse_recovery_request(&code.replace(&format!("&s={encoded}"), "")), None, "no set");

        let raw = |entries: &[(&[u8; 32], &[u8])]| {
            let mut bytes = Vec::new();
            for (key, power) in entries {
                bytes.extend_from_slice(*key);
                bytes.extend_from_slice(power);
            }
            base64url(&bytes)
        };
        let (a, b) = ([0x11u8; 32], [0x22u8; 32]);
        assert_eq!(decode_recovery_set(&raw(&[(&a, &[1]), (&b, &[0xac, 0x02])])), Some(vec![(a, 1), (b, 300)]));
        for (why, text) in [
            ("a power in a longer form than its shortest", raw(&[(&a, &[0x81, 0x00])])),
            ("a power of nothing", raw(&[(&a, &[0])])),
            ("keys out of order", raw(&[(&b, &[1]), (&a, &[1])])),
            ("a key twice", raw(&[(&a, &[1]), (&a, &[2])])),
            ("an entry cut short", raw(&[(&a, &[0x81])])),
            ("a key cut short", base64url(&[0x11; 20])),
            ("no entry", String::new()),
            ("a power past what a double holds", raw(&[(&a, &[0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x10])])),
            ("nine bytes of power", raw(&[(&a, &[0x81, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x01])])),
            ("padding", format!("{}=", raw(&[(&a, &[1])]))),
            ("a character outside the alphabet", raw(&[(&a, &[1])]).replace('E', "+")),
        ] {
            assert_eq!(decode_recovery_set(&text), None, "{why}: {text}");
        }
        // The largest power a double holds is read; the bits past the last
        // byte must be zero, so one spelling per set.
        let max = raw(&[(&a, &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x0f])]);
        assert_eq!(decode_recovery_set(&max), Some(vec![(a, MAX_RECOVERY_SET_POWER)]));
        // 34 bytes: 46 characters, the last carrying four bits past the bytes.
        let short = raw(&[(&a, &[0xac, 0x02])]);
        assert_eq!(short.len(), 46);
        let last = short.chars().last().unwrap();
        let next = BASE64URL[BASE64URL.iter().position(|&c| c as char == last).unwrap() + 1] as char;
        assert_eq!(decode_recovery_set(&format!("{}{next}", &short[..short.len() - 1])), None, "trailing bits set");
    }

    fn assent() -> RecoveryAssent {
        RecoveryAssent { member: 3, key: [0xcd; 32], signature: [0xef; 64], to_chain_id: "edet new %".into() }
    }

    /// **Both codes read back what they wrote**, whatever the chain ids carry,
    /// and as the wallet writes them: `URLSearchParams` escapes a space as
    /// `+` and every reserved byte as `%XX`, and a key no field names is
    /// passed over.
    #[test]
    fn the_recovery_codes_read_back_what_they_wrote() {
        let code = recovery_request_code(&request());
        assert!(code.starts_with("edet://recovery?f=edet+old+%26+co%3D1%3F%2F%C3%A9&h=1099511627776&a=abab"), "{code}");
        assert_eq!(parse_recovery_request(&code), Some(request()));
        assert_eq!(parse_recovery_request(&format!("  {code}\n")), Some(request()), "a scanned code's whitespace");
        assert_eq!(parse_recovery_request(&format!("{code}&x=1")), Some(request()), "an unknown key");
        let upper = code.replace(&"ab".repeat(32), &"AB".repeat(32));
        assert_eq!(parse_recovery_request(&upper), Some(request()), "hex in either case");

        let code = recovery_assent_code(&assent());
        assert_eq!(
            code,
            format!("edet://recovery-assent?m=3&k={}&s={}&t=edet+new+%25", "cd".repeat(32), "ef".repeat(64))
        );
        assert_eq!(parse_recovery_assent(&code), Some(assent()));
    }

    /// **A code is read whole or not at all**: another scheme (each code
    /// given to the other's parser among them), a field missing or named
    /// twice, a hash, a key or a signature one digit short or long or not hex,
    /// a number with a sign, an escape that is not two hex digits, a pair with
    /// no `=`, an empty chain id.
    #[test]
    fn a_malformed_recovery_code_reads_as_nothing() {
        let request = recovery_request_code(&request());
        let assent = recovery_assent_code(&assent());
        assert_eq!(parse_recovery_request(&assent), None, "an assent is not a request");
        assert_eq!(parse_recovery_assent(&request), None, "a request is not an assent");
        let hash = "ab".repeat(32);
        let malformed_requests = [
            request.replace("edet://recovery?", "edet://network?"),
            request.replace("&d=20734", ""),
            format!("{request}&d=20735"),
            request.replace(&hash, &"ab".repeat(31)),
            request.replace(&hash, &format!("{hash}a")),
            request.replace(&hash, &format!("{}zz", "ab".repeat(31))),
            request.replace("h=1099511627776", "h=+1"),
            request.replace("h=1099511627776", "h=-1"),
            request.replace("h=1099511627776", "h="),
            request.replace("d=20734", "d=18446744073709551616"),
            request.replace("%26", "%2"),
            request.replace("%26", "%zz"),
            request.replace("&h=", "&h"),
            request.replace("t=edet-refound%2B2", "t="),
            request.replace("t=edet-refound%2B2", "t=%0A"),
        ];
        for code in &malformed_requests {
            assert_eq!(parse_recovery_request(code), None, "{code}");
        }
        let sig = "ef".repeat(64);
        let malformed_assents = [
            assent.replace(&sig, &"ef".repeat(63)),
            assent.replace(&sig, &format!("{sig}e")),
            assent.replace(&"cd".repeat(32), &"cd".repeat(33)),
            assent.replace("m=3", "m=three"),
            assent.replace("&t=edet+new+%25", ""),
            assent.replace("edet://recovery-assent?", "edet://recovery?"),
        ];
        for code in &malformed_assents {
            assert_eq!(parse_recovery_assent(code), None, "{code}");
        }
    }
}
