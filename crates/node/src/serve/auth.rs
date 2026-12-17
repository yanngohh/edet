//! Viewer identification (the paper's §Implementation): resolves "who is asking" for a read, and the views act on the
//! answer — per-field visibility, the `whois` gate, `pending`'s
//! viewer-must-be-the-member rule (`serve::views`, the rulebook's endpoint table). An anonymous
//! caller is answered, and answered less.
//!
//! **One credential, signed per request.** A signed header set names either a
//! member id (`x-edet-viewer`) or the key itself (`x-edet-viewer-key`, the
//! only form onboarding can present), and both end at the same fact — this
//! caller controls a key the ledger attributes to a member, or a key nobody
//! holds yet — through `verify_signed_headers`'s one signed message, so the
//! window, the single-use rule and the binding to one request (the path, its
//! query and its body as it arrived) are reasoned about once.
//!
//! **A corridor partner's validator presents the same credential**, the
//! key-addressed form naming its CONSENSUS key, over the same message
//! (`viewer_auth_message`): a key of the partner set this ledger records for
//! the corridor the path names is a reader of that corridor's views, answered
//! in the clear (`CorridorReader`). The bytes signed are a member's, so
//! nothing a wallet signs moved; what the key may read is decided here, after
//! the signature verified, against the set the ledger records.
//!
//! There is no bearer token. A token minted from one signature is one
//! credential anybody on the path can replay for its whole lifetime; a
//! signature per read is spent at its first presentation (`super::replay`),
//! and the key that made it is the one the answer is sealed to (`SealTo`).
//! Nor is there a third form: the
//! client embeds no node, so no read arrives over Tauri IPC and nothing
//! carries these values as command arguments.
//!
//! **A read is charged to who signed it** (`bill_signed_read`): a credential
//! that verifies spends the bucket of the member it admits, wherever the read
//! comes from, and anything else, an anonymous read and a credential that does
//! not verify alike, spends the source's. The signature is checked before the
//! charge, so what is checked is paid for first: out of the source's read
//! tokens when it has them, else out of a small allowance of failed checks
//! (`NodeCore::claim_gate`), and a check that verifies spends neither.
//!
//! Every read checks the signature against the member's keyset as it stands,
//! so a key a rotation removed stops reading at the next request. Suspension
//! is not checked: a suspended member may lower its seed, leave and propose
//! its own `Unsuspend` (`apply::may_govern`), and every one of those starts
//! from reading its own record.
//!
//! Structurally parallel to `p2p::admit`, a validator's credential on the
//! gossip routes: both are checks ahead of a handler, paid for before they
//! are made, reusing the same Ed25519 verification shape
//! `block::SignedTx::verify` already established for writes.

use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use ed25519_dalek::{Signature, VerifyingKey};

use edet_state::types::{Key, MemberId};

use super::core::{ClaimGate, Source};
use super::driver::Node;
use super::replay::{Admission, Holder};

/// Replay bound for a §Standing signed read (small skew window, checked both
/// directions): reused from the same rationale `tx_digest`/`SignedTx`
/// already establish for writes — the signature binds the caller to
/// content only they control (here: the request target, the body and a
/// timestamp), so a captured request is only ever presentable within this
/// window, and only with the one path, query and body it was signed over;
/// inside it, `super::replay` admits it once.
pub const TIMESTAMP_SKEW_SECS: u64 = 60;

/// Real wall-clock seconds, independent of the ledger's own epoch clock: a
/// credential's window is a device-clock concept, not an economic one, so it
/// runs on actual time and is never denominated in epochs.
pub(crate) fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) const VIEWER_HEADER: &str = "x-edet-viewer";
pub(crate) const VIEWER_SIG_HEADER: &str = "x-edet-viewer-sig";
pub(crate) const VIEWER_TS_HEADER: &str = "x-edet-viewer-ts";
/// Names the KEY the caller holds, in place of `x-edet-viewer`'s member id.
///
/// The id-addressed form cannot serve a caller that does not yet know its
/// own member id, and that is not a corner case: it is exactly the state
/// every device is in during onboarding. A restoring device has re-derived
/// its key from a recovery phrase and is asking the ledger which membership
/// holds it; a newly-created identity is polling for its own admission. Both
/// hold a key and no id, so neither can fill in `x-edet-viewer`. Without this
/// header those two flows have no credential they can possibly present.
pub(crate) const VIEWER_KEY_HEADER: &str = "x-edet-viewer-key";
/// The 16 random bytes that make two identical requests two different
/// credentials.
///
/// **Ed25519 is deterministic.** Without this header a wallet reading
/// `/members` twice in the same second produces the identical signature both
/// times, so the replay cache below would refuse the second — the honest one.
/// The nonce is part of the signed bytes, so it is the caller who chooses it
/// and nobody in the middle who can vary it.
pub(crate) const VIEWER_NONCE_HEADER: &str = "x-edet-viewer-nonce";
/// The consensus key of the node a credential is FOR, hex; absent on a
/// credential bound to no node (`viewer_auth_message_for`).
pub(crate) const VIEWER_NODE_HEADER: &str = "x-edet-viewer-node";

/// Every header this module reads, so `http.rs`'s CORS allowlist is derived
/// from the list rather than repeating it.
///
/// Worth the indirection: a header missing from the allowlist does not
/// degrade to an unauthenticated read, it makes the browser refuse to send
/// the request at all — the failure surfaces as an opaque transport error
/// far from its cause, which is exactly how `VIEWER_KEY_HEADER` was missed
/// on its first run.
pub(crate) const VIEWER_HEADERS: [&str; 6] =
    [VIEWER_HEADER, VIEWER_KEY_HEADER, VIEWER_SIG_HEADER, VIEWER_TS_HEADER, VIEWER_NONCE_HEADER, VIEWER_NODE_HEADER];

/// The domain tag every viewer credential opens with (`viewer_auth_message`):
/// what a consensus key may sign beside its attestations and votes, which are
/// all signatures over 32-byte digests, so no credential's bytes are ever one
/// of theirs (`engine_context::KeyRing::sign_read` refuses anything else).
pub const VIEWER_DOMAIN: &str = "edet-view-v5";

/// The exact bytes a viewer signature covers:
/// `"edet-view-v5\n<chain>\n<node key hex or empty>\n<METHOD> <path?query>\n<sha256(body) hex>\n<unix_secs>\n<nonce hex>"`.
/// Ed25519 signs this message directly — no separate digest step like
/// `tx_digest`'s encode-then-sha256, since Ed25519 already hashes internally.
///
/// **The request target is the path AND its query**, exactly as the request
/// line carries it (`request_target`), which is also what a validator's
/// attestation names (`http::attest_answer`). Bound to the path alone, a page
/// of a listing could be re-pointed on the path — `?after=` rewritten under a
/// credential that still verifies — and the honest original then answered
/// `Replayed`.
///
/// **The body is in the message as its SHA-256, over the bytes ON THE WIRE**
/// (`body_digest`, taken by `http::bind_body` before any handler): a read
/// carries none and signs the digest of nothing, and `/tx/check` signs the
/// draft it asks about. Bound to the method and target alone, a hop on the
/// plain-HTTP path could put another draft under a credential it captured,
/// spending the dry run and the token it takes from the party's bucket
/// (`NodeCore::allow_dry_run`) on the swapped draft, and the honest original
/// would then be answered `Replayed`. The digest is of what arrived, not
/// of what a sealed body opens to (`http::SealedJson`): the wire bytes are
/// what a hop can rewrite, the envelope they carry fixes what it opens to, and
/// the credential is checked before any envelope is opened, so a caller that
/// cannot sign buys no key agreement. The wallet seals first and signs the
/// envelope it sends (`ui/wallet/src/lib/api/transport.ts::postSealed`).
///
/// **The domain tag and the chain id are both bindings, not decoration.** The
/// tag says what kind of thing was signed, so a viewer credential can never be
/// reinterpreted as a payload of another kind however the bytes line up. The
/// chain id says WHICH LEDGER it authenticates against: without it, a
/// credential captured in transit — the headers travel in clear on plain HTTP
/// — reads as that member on every other chain where the same key is a
/// member, for the whole 60-second window.
///
/// **The node is a binding too.** Each node keeps its own replay cache, so a
/// credential read off the wire is spent at the node that takes it first and
/// still fresh at every other node of the ledger for the rest of its window,
/// where presenting it charges its holder's share of that node's cache. A
/// credential that names the consensus key of the node it is for
/// (`x-edet-viewer-node`) is refused at any node that does not hold that key
/// (`ViewerAuthError::WrongNode`), before its signature is checked and before
/// anything is spent. The wallet names the key that attested its last read
/// from that URL (`ui/wallet/src/lib/api/transport.ts::attestedNodeKey`); a node it has
/// no key for yet, and a corridor service's read of a partner, are signed
/// with the line empty (`viewer_auth_message`), and such a credential is good
/// at any node once.
///
/// **The nonce is what makes the credential single-use.** Ed25519 is
/// deterministic, so two honest reads of one path in one second would
/// otherwise carry the identical signature and a signature-keyed replay cache
/// (`super::replay`) would refuse the second. The version moves with the
/// bytes: a wallet and a node disagreeing about the message would otherwise
/// fail as a bad signature, which reads as a wrong key.
pub fn viewer_auth_message_for(
    chain_id: &str,
    node: Option<&Key>,
    method: &str,
    target: &str,
    body_digest: &[u8; 32],
    ts: u64,
    nonce_hex: &str,
) -> Vec<u8> {
    let body = crate::block::hex32(body_digest);
    let node = node.map(crate::block::hex32).unwrap_or_default();
    format!("{VIEWER_DOMAIN}\n{chain_id}\n{node}\n{method} {target}\n{body}\n{ts}\n{nonce_hex}").into_bytes()
}

/// The message of a credential bound to no node (`viewer_auth_message_for`
/// with an empty node line): what a reader signs that knows no node's key.
pub fn viewer_auth_message(
    chain_id: &str,
    method: &str,
    target: &str,
    body_digest: &[u8; 32],
    ts: u64,
    nonce_hex: &str,
) -> Vec<u8> {
    viewer_auth_message_for(chain_id, None, method, target, body_digest, ts, nonce_hex)
}

/// The digest a credential carries of its request's body: SHA-256 of the
/// bytes as they arrived, the empty body's for a read.
pub fn body_digest(body: &[u8]) -> [u8; 32] {
    crate::block::sha256(body)
}

/// **The digest of the body a request arrived with**, put in its extensions by
/// `http::bind_body` for every request carrying a viewer header, before any
/// extractor runs: a header extractor cannot read the body, which the handler's
/// own extractor consumes after it.
#[derive(Clone, Copy)]
pub(crate) struct BodyDigest(pub(crate) [u8; 32]);

/// The request target a credential is signed over: the path and, where the
/// request has one, its query, as they arrived.
pub(crate) fn request_target(uri: &axum::http::Uri) -> &str {
    uri.path_and_query().map(|p| p.as_str()).unwrap_or_else(|| uri.path())
}

/// The nonce a credential carries, as the caller wrote it.
///
/// Checked for LENGTH and hex, and otherwise opaque: what it has to be is
/// unpredictable to whoever is reading the wire, and that is the caller's own
/// interest to serve. A node that tried to police randomness would be
/// asserting something it cannot check.
const VIEWER_NONCE_HEX_LEN: usize = 32;

/// Why a claimed viewer identity didn't resolve. Every variant is a hard
/// rejection at the extractor boundary — 401, or 429 for a full share — and a
/// credential that IS present but doesn't check out is never silently
/// downgraded to anonymous, per the fail-closed style the module comments
/// elsewhere in this crate keep to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViewerAuthError {
    MalformedHeader,
    UnknownMember,
    BadSignature,
    StaleTimestamp,
    /// A key-addressed proof whose signature VERIFIED against the key it
    /// names, but that key belongs to no member of this ledger.
    ///
    /// Kept separate from `UnknownMember` because the two mean opposite
    /// things to a caller. `UnknownMember` is a claim that failed — someone
    /// asserted they are member N and could not back it. This is a claim
    /// that succeeded and simply names nobody: the holder of a key the
    /// ledger has never admitted is, correctly, anonymous. Onboarding lives
    /// in exactly that state while it waits for a sponsor, so the read path
    /// resolves it to `None` rather than 401 (see the `Viewer` extractor).
    ///
    /// Carries the key, because the caller that cares about it — the pending
    /// pool, where a newcomer co-signs the trade that will seat them — needs
    /// the name the proof DID establish. Re-deriving it meant a second
    /// construction of the signed message beside the one that is enforced,
    /// which is exactly the shape that drifts.
    UnattributedKey(Key),
    /// This exact signature has already been presented inside its window.
    ///
    /// The headers travel in clear, so whoever reads a credential off the wire
    /// could present it again as that member for the rest of the 60-second
    /// skew. Refusing the second presentation makes a captured credential
    /// worthless. Distinct from `BadSignature` because it is: the signature is
    /// perfectly good and it has been spent.
    Replayed,
    /// The signature verified, and its holder's share of the replay window is
    /// full (`super::replay`): this holder has signed more reads inside one
    /// window than one source's read budget admits. Answered 429, because it
    /// is a rate and passes; the credential is not spent, so a retry with it is
    /// admitted once the share has room.
    Saturated,
    /// The credential names the consensus key of a node, and this node holds
    /// no such key: it was signed for another. Refused before the signature
    /// is checked and before anything is spent (`Credential::check_node`).
    WrongNode,
}

impl ViewerAuthError {
    fn message(&self) -> &'static str {
        match self {
            ViewerAuthError::MalformedHeader => "malformed viewer auth header",
            ViewerAuthError::UnknownMember => "unknown member",
            ViewerAuthError::BadSignature => "bad signature",
            ViewerAuthError::StaleTimestamp => "stale or future timestamp",
            ViewerAuthError::UnattributedKey(_) => "no member holds this key",
            ViewerAuthError::Replayed => "replayed viewer signature",
            ViewerAuthError::Saturated => "too many signed reads inside one window",
            ViewerAuthError::WrongNode => "credential signed for another node",
        }
    }
}

impl IntoResponse for ViewerAuthError {
    fn into_response(self) -> Response {
        let status = match self {
            ViewerAuthError::Saturated => StatusCode::TOO_MANY_REQUESTS,
            _ => StatusCode::UNAUTHORIZED,
        };
        (status, self.message()).into_response()
    }
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// A credential as its headers carry it: parsed, inside its window, and not
/// yet verified.
///
/// **Checked in three steps so the curve work runs off the node lock**, the
/// lock every commit needs: what the signature is checked against is read off
/// the ledger under the lock (`facts`), the signature is verified with no lock
/// held (`verify`), and the key it verified under is attributed and the
/// credential spent under the lock again (`Verified::admit`). An id-addressed
/// credential tries every key its member holds, up to eight curve operations a
/// read, and none of them holds a block behind it.
pub(crate) struct Credential {
    sig: Signature,
    ts: u64,
    nonce_hex: String,
    claim: Claim,
    /// The consensus key of the node it is for, where it names one.
    node: Option<Key>,
}

/// Who a credential says signed it.
enum Claim {
    /// `x-edet-viewer-key`: this key, verifiable with no ledger lookup.
    Key(Key),
    /// `x-edet-viewer`: some key this member holds.
    Member(MemberId),
}

/// What a credential is checked against, read under the lock: the chain the
/// message names and the keys its claim may have signed with.
pub(crate) struct Facts {
    chain_id: String,
    keys: Vec<Key>,
}

/// A credential whose signature verified, and the key it verified under.
pub(crate) struct Verified {
    sig: Signature,
    ts: u64,
    claim: Claim,
    key: Key,
}

impl Credential {
    /// Parse the headers and check the window. No ledger, no curve.
    ///
    /// The key header takes precedence when both are present: it is the
    /// strictly more specific claim (one named key, not "some key of member
    /// N"), and letting the weaker one win would make which check ran depend on
    /// header order — and a malformed key header refuses rather than falling
    /// through to the id.
    pub(crate) fn parse(headers: &HeaderMap, now_secs: u64) -> Result<Credential, ViewerAuthError> {
        let sig_hex = headers
            .get(VIEWER_SIG_HEADER)
            .and_then(|v| v.to_str().ok())
            .ok_or(ViewerAuthError::MalformedHeader)?;
        let ts_str = headers
            .get(VIEWER_TS_HEADER)
            .and_then(|v| v.to_str().ok())
            .ok_or(ViewerAuthError::MalformedHeader)?;
        let nonce_hex = headers
            .get(VIEWER_NONCE_HEADER)
            .and_then(|v| v.to_str().ok())
            .ok_or(ViewerAuthError::MalformedHeader)?;
        if nonce_hex.len() != VIEWER_NONCE_HEX_LEN || hex_decode(nonce_hex).is_none() {
            return Err(ViewerAuthError::MalformedHeader);
        }
        let ts: u64 = ts_str.parse().map_err(|_| ViewerAuthError::MalformedHeader)?;
        let sig_bytes = hex_decode(sig_hex).ok_or(ViewerAuthError::MalformedHeader)?;
        let sig = Signature::from_slice(&sig_bytes).map_err(|_| ViewerAuthError::MalformedHeader)?;

        // Checked before either claim: a stale request is stale whichever way
        // it named its caller, and doing it first keeps the window uniform.
        if now_secs.abs_diff(ts) > TIMESTAMP_SKEW_SECS {
            return Err(ViewerAuthError::StaleTimestamp);
        }
        let claim = if let Some(key_hex) = headers.get(VIEWER_KEY_HEADER).and_then(|v| v.to_str().ok()) {
            let key: Key = hex_decode(key_hex)
                .and_then(|b| b.try_into().ok())
                .ok_or(ViewerAuthError::MalformedHeader)?;
            VerifyingKey::from_bytes(&key).map_err(|_| ViewerAuthError::MalformedHeader)?;
            Claim::Key(key)
        } else {
            let id_str = headers
                .get(VIEWER_HEADER)
                .and_then(|v| v.to_str().ok())
                .ok_or(ViewerAuthError::MalformedHeader)?;
            Claim::Member(id_str.parse().map_err(|_| ViewerAuthError::MalformedHeader)?)
        };
        // Present and malformed refuses; absent is a credential bound to no
        // node.
        let node = match headers.get(VIEWER_NODE_HEADER) {
            None => None,
            Some(v) => Some(
                v.to_str()
                    .ok()
                    .and_then(hex_decode)
                    .and_then(|b| Key::try_from(b).ok())
                    .ok_or(ViewerAuthError::MalformedHeader)?,
            ),
        };
        Ok(Credential { sig, ts, nonce_hex: nonce_hex.to_string(), claim, node })
    }

    /// **Is this credential for this node?** One that names no node is good
    /// anywhere; one that names a key is good only where `holds` says this
    /// node holds that key (`attest::HoldsKey`, unset on a node that validates
    /// for nobody, which holds none). Cheap and off the lock, so it runs
    /// before any signature is checked: a credential signed for another node
    /// costs this one a comparison and spends nothing.
    pub(crate) fn check_node(&self, holds: Option<&crate::attest::HoldsKey>) -> Result<(), ViewerAuthError> {
        match &self.node {
            None => Ok(()),
            Some(key) if holds.is_some_and(|h| h(key)) => Ok(()),
            Some(_) => Err(ViewerAuthError::WrongNode),
        }
    }

    /// What the signature is checked against, read off `state` — under the
    /// lock, and nothing but map lookups. An id no member holds is refused
    /// here; a key is looked up only once its signature has verified
    /// (`Verified::admit`), so a caller who cannot sign learns nothing about
    /// whether the key it named is on the ledger.
    pub(crate) fn facts(&self, state: &edet_state::State) -> Result<Facts, ViewerAuthError> {
        let keys = match self.claim {
            Claim::Key(key) => vec![key],
            Claim::Member(id) => state.members.get(&id).ok_or(ViewerAuthError::UnknownMember)?.keys.clone(),
        };
        Ok(Facts { chain_id: state.chain_id.clone(), keys })
    }

    /// The curve work, with no lock held: the first key of `facts` the
    /// signature verifies under, over `METHOD target` and the body's digest.
    pub(crate) fn verify(
        self,
        facts: &Facts,
        method: &str,
        target: &str,
        body: &[u8; 32],
    ) -> Result<Verified, ViewerAuthError> {
        let msg = viewer_auth_message_for(
            &facts.chain_id,
            self.node.as_ref(),
            method,
            target,
            body,
            self.ts,
            &self.nonce_hex,
        );
        let sig = self.sig.to_bytes();
        let key = facts
            .keys
            .iter()
            .find(|key| super::pending::ed25519_verify(key, &msg, &sig))
            .copied()
            .ok_or(ViewerAuthError::BadSignature)?;
        Ok(Verified { sig: self.sig, ts: self.ts, claim: self.claim, key })
    }
}

impl Verified {
    /// **Whom the key that verified belongs to**, read off `state` and
    /// spending nothing: the member and the key (`admit` says how the two
    /// claims are held to the keyset as it stands now), or why it names
    /// nobody. The charge for a read is decided on this before the credential
    /// is spent (`bill_signed_read`).
    fn attribute(&self, state: &edet_state::State) -> Result<(MemberId, Key), ViewerAuthError> {
        match self.claim {
            Claim::Key(key) => match state.key_index.get(&key).copied() {
                None => Err(ViewerAuthError::UnattributedKey(key)),
                Some(id) if state.members.get(&id).is_some_and(|m| m.has_key(&key)) => Ok((id, key)),
                Some(_) => Err(ViewerAuthError::BadSignature),
            },
            Claim::Member(id) => match state.members.get(&id) {
                None => Err(ViewerAuthError::UnknownMember),
                Some(m) if m.keys.contains(&self.key) => Ok((id, self.key)),
                Some(_) => Err(ViewerAuthError::BadSignature),
            },
        }
    }

    /// The key the signature verified under, and whether the credential named
    /// it (`x-edet-viewer-key`) rather than a member: only a named key can be
    /// a partner validator's, since a partner's consensus key is no member's
    /// here.
    fn named_key(&self) -> Option<Key> {
        match self.claim {
            Claim::Key(key) => Some(key),
            Claim::Member(_) => None,
        }
    }

    /// Spend the credential in `holder`'s share, under the lock, after the
    /// caller attributed it.
    fn spend(
        &self,
        seen: &mut super::replay::SeenSignatures,
        holder: Holder,
        now_secs: u64,
    ) -> Result<(), ViewerAuthError> {
        match seen.admit(self.sig.to_bytes(), holder, self.ts, now_secs, TIMESTAMP_SKEW_SECS) {
            Admission::Fresh => Ok(()),
            Admission::Replayed => Err(ViewerAuthError::Replayed),
            Admission::Full => Err(ViewerAuthError::Saturated),
        }
    }

    /// Name the caller and spend the credential, under the lock.
    ///
    /// A key-addressed proof is attributed now, after it verified. An
    /// id-addressed one is held to the member's keyset as it stands NOW, so a
    /// key a rotation removed between the two steps reads as a bad signature,
    /// as it would have a moment later. **A key-addressed proof under a key a
    /// rotation retired reads the same**: the key still names its account
    /// (`Member.retired_keys`, kept in the key index) and signs nothing, so
    /// it is neither the member nor a stranger with no row.
    pub(crate) fn admit(
        self,
        state: &edet_state::State,
        seen: &mut super::replay::SeenSignatures,
        now_secs: u64,
    ) -> Result<(MemberId, Key), ViewerAuthError> {
        let attributed = self.attribute(state);
        // **Spent AFTER the signature verified, and only then.** A store fed
        // by unverified bytes is one anybody can fill for the cost of sending
        // them; here every entry cost a signature, and it is counted in the
        // share of whoever made it — the member the key resolves to, or the one
        // class of keys no member holds. The credential is spent even when it
        // names such a key (`UnattributedKey`), because that proof verified too
        // and is just as replayable — but never when the signature itself
        // failed, or a bad signature would burn the nonce an honest retry is
        // about to use.
        let holder = match &attributed {
            Ok((id, _)) => Some(Holder::Member(*id)),
            Err(ViewerAuthError::UnattributedKey(_)) => Some(Holder::Unattributed),
            Err(_) => None,
        };
        if let Some(holder) = holder {
            self.spend(seen, holder, now_secs)?;
        }
        attributed
    }
}

/// Verify a §Standing signed-header request against `state`: returns the member id
/// and the specific key (of that member's current keyset) whose signature
/// verified, or the reason verification failed. The three steps of
/// [`Credential`] in a row, for a caller holding the state already; the
/// extractors take them one at a time, around the node lock
/// (`authenticate`).
///
/// Two ways to name the caller, both proving the same thing — possession of
/// a key the ledger attributes to a member — and both signing the identical
/// `viewer_auth_message`, so the replay, target- and body-binding properties
/// are shared rather than reasoned about twice:
///
///   - `x-edet-viewer`: a member id. The signature is checked against every
///     key in that member's current keyset, so a rotation does not
///     invalidate a client that reaches for a still-listed key.
///   - `x-edet-viewer-key`: a public key. The signature is checked against
///     that key alone — it is supplied in the request, so it is verifiable
///     with no ledger lookup at all — and the ledger is then asked who holds
///     it. This is what a caller uses when it holds a key but does not know
///     its own id (see `VIEWER_KEY_HEADER`).
///
/// The key-addressed form grants nothing the id-addressed form does not:
/// both end at "this caller controls a key member M holds", which is the
/// same fact by either route, and neither can be produced without the
/// private half.
#[cfg(test)]
pub(crate) fn verify_signed_headers(
    state: &edet_state::State,
    seen: &mut super::replay::SeenSignatures,
    headers: &HeaderMap,
    method: &str,
    target: &str,
    body: &[u8],
    now_secs: u64,
) -> Result<(MemberId, Key), ViewerAuthError> {
    let credential = Credential::parse(headers, now_secs)?;
    let facts = credential.facts(state)?;
    credential
        .verify(&facts, method, target, &body_digest(body))?
        .admit(state, seen, now_secs)
}

/// The extractors' check, holding the node lock only to read what the
/// signature is checked against and to spend it — never while it verifies.
///
/// Over the digest `http::bind_body` left in the extensions. A request whose
/// body no layer read has nothing its credential can be checked over, and is
/// refused as a signature that does not verify, never checked over an empty
/// body it may not have.
fn authenticate(node: &Node, parts: &Parts, now_secs: u64) -> Result<(MemberId, Key), ViewerAuthError> {
    // Settled where the read was charged (`bill_signed_read`): checked once.
    if let Some(Authenticated(settled)) = parts.extensions.get::<Authenticated>() {
        return settled.clone();
    }
    let credential = Credential::parse(&parts.headers, now_secs)?;
    credential.check_node(node.holds_key.get())?;
    let BodyDigest(body) = *parts.extensions.get::<BodyDigest>().ok_or(ViewerAuthError::BadSignature)?;
    let facts = credential.facts(&node.lock().replica.state)?;
    let verified = credential.verify(&facts, parts.method.as_str(), request_target(&parts.uri), &body)?;
    let mut guard = node.lock();
    let core = &mut *guard;
    verified.admit(&core.replica.state, &mut core.seen, now_secs)
}

/// **What the credential of a request came to**, put in its extensions by the
/// charge that checked and spent it (`bill_signed_read`) for the extractor to
/// answer with: a credential is verified once, not once to price the read and
/// again to serve it. Only the server puts it there.
#[derive(Clone)]
pub(crate) struct Authenticated(Result<(MemberId, Key), ViewerAuthError>);

/// Whose budget a read that carries a viewer credential spends
/// (`bill_signed_read`).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Billed {
    /// The credential verified and was spent, and the member it admits paid
    /// for the read out of its own bucket.
    Member,
    /// It verified, and that member's bucket is spent: the read is refused,
    /// charged to nobody, and the credential is not spent.
    MemberDry,
    /// Nobody signed it that the read can be charged to: an unattributed key,
    /// a signature that fails, a credential spent or for another node, a
    /// source with nothing left to be checked on. The source pays, as it does
    /// for any read.
    Source,
}

/// **Charge a read that carries a viewer credential to the member that signed
/// it**, ahead of the read's price (`http::read_rate_limit`), and settle the
/// credential for the extractor (`Authenticated`).
///
/// A credential that verifies is the member's: the read spends that member's
/// bucket (`NodeCore::allow_member_read_cost`) wherever it comes from, so
/// members behind one address are not one party, and traffic nobody signed
/// from that address spends the address's bucket and none of theirs. One that
/// does not verify (a signature that fails, a key no member holds, a
/// credential already spent, a member's replay share full) is charged to the
/// source like any read, so a stranger cannot spend a member's budget by naming
/// it and a forger cannot step round the address's.
///
/// **The check is paid for before it is made, and bounded per address.** Naming
/// a member is free and verifying is a curve operation, up to eight for an id
/// that holds that many keys, so a claim is checked only where its source can
/// bear it (`NodeCore::claim_gate`): out of the source's own read tokens, which
/// a claim that fails is charged like any read, or, once those are spent, out of
/// a small allowance only a claim that FAILS takes from. A claim that verifies
/// spends none of either from the source, so a flood of anonymous reads from an
/// address does not hold the members behind it off; what can is a flood of
/// forged claims from it, past the source's tokens and the allowance, until they
/// refill. A spent signature, a credential for another node and one the window
/// has closed on are turned away before any check, and the signature is checked
/// with no lock held. The work one address can force is therefore its read
/// budget's worth of failed checks and the allowance's, and its verified checks
/// are each a signature of a member whose own bucket paid for the read.
///
/// The credential is spent only after the member's bucket took the charge, so
/// a read refused at a spent bucket leaves it good, and a charge is handed back
/// if the credential then turns out spent.
pub(crate) fn bill_signed_read(
    node: &Node,
    req: &mut axum::extract::Request,
    body: &[u8; 32],
    source: &Source,
    cost: f64,
) -> Billed {
    let now = now_unix_secs();
    let Ok(credential) = Credential::parse(req.headers(), now) else { return Billed::Source };
    if credential.check_node(node.holds_key.get()).is_err() {
        return Billed::Source;
    }
    let (facts, gate) = {
        let mut guard = node.lock();
        let core = &mut *guard;
        if core.seen.holds(&credential.sig.to_bytes()) {
            return Billed::Source;
        }
        let Ok(facts) = credential.facts(&core.replica.state) else { return Billed::Source };
        (facts, core.claim_gate(source))
    };
    if gate == ClaimGate::Shut {
        return Billed::Source;
    }
    #[cfg(test)]
    {
        node.lock().claims_verified += 1;
    }
    let verified = credential.verify(&facts, req.method().as_str(), request_target(req.uri()), body);
    let failed = |req: &mut axum::extract::Request, why: ViewerAuthError| {
        if gate == ClaimGate::OnAllowance {
            node.lock().spend_claim_allowance(source);
        }
        req.extensions_mut().insert(Authenticated(Err(why)));
        Billed::Source
    };
    let Ok(verified) = verified else { return failed(req, ViewerAuthError::BadSignature) };
    let mut guard = node.lock();
    let core = &mut *guard;
    let Ok((member, _)) = verified.attribute(&core.replica.state) else {
        // A key no member holds, or one a rotation retired: nobody's, whatever
        // it verified under, so the source pays. Spent as the extractor would.
        let settled = verified.admit(&core.replica.state, &mut core.seen, now);
        drop(guard);
        return failed(req, settled.err().unwrap_or(ViewerAuthError::BadSignature));
    };
    if !core.allow_member_read_cost(member, cost) {
        return Billed::MemberDry;
    }
    match verified.admit(&core.replica.state, &mut core.seen, now) {
        Ok(admitted) => {
            req.extensions_mut().insert(Authenticated(Ok(admitted)));
            Billed::Member
        }
        Err(why) => {
            core.refund_member_read(member, cost);
            drop(guard);
            failed(req, why)
        }
    }
}

pub(crate) fn has_any_viewer_header(headers: &HeaderMap) -> bool {
    VIEWER_HEADERS.iter().any(|h| headers.contains_key(*h))
}

/// **The key a verified credential names, which the answer is sealed to**
/// (`http::seal_answer`, `super::sealed`).
///
/// The sealing layer puts an empty slot in the request's extensions, and the
/// extractor that VERIFIES a credential fills it with the key whose signature
/// verified — a member's, or one no member holds yet. A read with no
/// credential, or one refused, leaves it empty and is answered in the clear.
/// The rule is the request's and never the endpoint's: the extractor does not
/// know what the handler will answer, and need not.
#[derive(Clone, Default)]
pub(crate) struct SealTo(Arc<std::sync::OnceLock<Key>>);

impl SealTo {
    pub(crate) fn get(&self) -> Option<Key> {
        self.0.get().copied()
    }

    /// Name `key` as the recipient of the answer to the request in `parts`.
    fn name(parts: &Parts, key: Key) {
        if let Some(slot) = parts.extensions.get::<SealTo>() {
            let _ = slot.0.set(key);
        }
    }
}

/// `viewer: Option<u64>`, resolved before any read view is built.
/// `None` means anonymous/unauthenticated — every endpoint still ANSWERS it,
/// and answers it less (`serve::views`). A request carrying any viewer header is
/// verified as a signed header set and refused when it does not check out;
/// one carrying none is anonymous, not an error.
pub struct Viewer(pub Option<u64>);

#[async_trait::async_trait]
impl FromRequestParts<Arc<Node>> for Viewer {
    type Rejection = ViewerAuthError;

    async fn from_request_parts(parts: &mut Parts, node: &Arc<Node>) -> Result<Self, Self::Rejection> {
        if has_any_viewer_header(&parts.headers) {
            return match authenticate(node, parts, now_unix_secs()) {
                Ok((id, key)) => {
                    SealTo::name(parts, key);
                    Ok(Viewer(Some(id)))
                }
                // Not a downgrade of a credential that failed — the
                // signature verified, it just names a key this ledger has
                // never admitted, and the honest identity for its holder is
                // nobody. 401 here would break the one flow that legitimately
                // occupies this state: a newly created identity polling for
                // its own admission, which must be able to keep asking (and
                // be told "not yet") until a sponsor acts. Its answer is
                // still sealed to the key that asked, like every signed read.
                Err(ViewerAuthError::UnattributedKey(key)) => {
                    SealTo::name(parts, key);
                    Ok(Viewer(None))
                }
                Err(e) => Err(e),
            };
        }
        Ok(Viewer(None))
    }
}

/// The caller as a PARTY rather than as a member: `Party::Member` when the
/// ledger attributes their key, `Party::Key` when the proof verified and names
/// a key no member holds.
///
/// `Viewer` collapses that second case to anonymous, which is right for every
/// read whose subject is a member — a key nobody holds is nobody, and a reader
/// who is nobody sees the public row. It is wrong for exactly one surface: the
/// pending pool, where a newcomer must be able to see and co-sign
/// the first trade that will seat their account. So this extractor exists
/// beside `Viewer` rather than replacing it, and it is used only there.
///
/// It grants nothing `Viewer` does not. Both end at "this caller controls this
/// key"; this one simply keeps the key instead of discarding it when the
/// ledger has no name for it, and the handler still has to decide what a
/// caller who is only a key may see.
pub struct ViewerParty(pub Option<edet_state::types::Party>);

#[async_trait::async_trait]
impl FromRequestParts<Arc<Node>> for ViewerParty {
    type Rejection = ViewerAuthError;

    async fn from_request_parts(parts: &mut Parts, node: &Arc<Node>) -> Result<Self, Self::Rejection> {
        use edet_state::types::Party;
        if has_any_viewer_header(&parts.headers) {
            return match authenticate(node, parts, now_unix_secs()) {
                Ok((id, key)) => {
                    SealTo::name(parts, key);
                    Ok(ViewerParty(Some(Party::Member(id))))
                }
                // The one case `Viewer` throws away. The signature verified;
                // what the ledger cannot do is give the holder a name yet.
                Err(ViewerAuthError::UnattributedKey(key)) => {
                    SealTo::name(parts, key);
                    Ok(ViewerParty(Some(Party::Key(key))))
                }
                Err(e) => Err(e),
            };
        }
        Ok(ViewerParty(None))
    }
}

/// **Who reads a corridor's views** (`/corridor/<P>/send/<n>`,
/// `/corridor/<P>/mirror/<n>`), resolved before the view is built.
///
/// **The crossing is sealed like a domestic purchase**: those views answer the
/// partner's validators, whose ledger mirrors and settles on what they read,
/// and the parties to the payment, and nobody else
/// (`views::corridor_send_access`). A partner's validator presents the
/// key-addressed credential naming a consensus key of the set this ledger
/// RECORDS for the corridor the path names (`Corridor.partner_set`, whatever
/// the corridor's status): it is answered in the clear, so its validators can
/// attest one body and its ledger parses the exact bytes, and the reader being
/// a partner validator is no secret, the request already says it. Any other
/// verified credential is a party's, answered sealed to its key as every
/// signed read is (`SealTo`). A key of a set a set update replaced is
/// such a party, and a stranger's.
///
/// The signature is verified with no lock held and the credential spent under
/// it, as `Viewer`'s, a partner's in a share of its own (`Holder::Partner`).
pub(crate) enum CorridorReader {
    /// No credential.
    Anonymous,
    /// A consensus key of the partner set recorded for the corridor the path
    /// names.
    Partner,
    /// Any other verified credential: the member its key belongs to, if any,
    /// and the key, which the answer is sealed to.
    Party { member: Option<MemberId>, key: Key },
}

/// The partner chain id a corridor path names (`/corridor/<P>/...`), as the
/// request line carries it.
fn corridor_named(path: &str) -> Option<&str> {
    path.strip_prefix("/corridor/")?.split('/').next().filter(|p| !p.is_empty())
}

/// **Which recorded set a partner validator's read is checked against**
/// (`corridor_partner`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PartnerRead<'a> {
    /// A page of the corridor's line or mirrors (`/corridor/<P>/...`), or the
    /// partner's own row of it (`/corridors/<P>`): the set the corridor to `P`
    /// records.
    Corridor(&'a str),
    /// The set and the unit a partner's service confirms
    /// (`/network/validators`, `/corridor/unit`), which name no corridor: the
    /// set any corridor records.
    Any,
}

/// **The reads a partner's corridor service makes as a validator**, and the
/// set each is checked against: its pages, and its duties, the set, the unit
/// and the rate (`corridor::Service`). `None` for every other path, a route
/// search's included (`/corridor/route`), which a partner's service makes on
/// behalf of anonymous searchers and which stays the source's.
pub(crate) fn partner_read(path: &str) -> Option<PartnerRead<'_>> {
    match path {
        "/network/validators" | "/corridor/unit" => Some(PartnerRead::Any),
        "/corridor/route" => None,
        _ => match path.strip_prefix("/corridors/") {
            Some(partner) => (!partner.is_empty() && !partner.contains('/')).then_some(PartnerRead::Corridor(partner)),
            None => corridor_named(path).map(PartnerRead::Corridor),
        },
    }
}

/// Whether `path` is one of a partner's duty reads (`partner_read`): the
/// set, the unit, the partner's row. Their views take no viewer, so no
/// extractor spends the credential and `corridor_partner` does.
pub(crate) fn is_partner_duty(path: &str) -> bool {
    path == "/network/validators"
        || path == "/corridor/unit"
        || matches!(partner_read(path), Some(PartnerRead::Corridor(_)) if path.starts_with("/corridors/"))
}

/// **The recorded partner validator whose read this is, if it is one**,
/// ahead of the charge (`http::read_rate_limit`): a page of a corridor, or one
/// of the duties a partner's service confirms (the set, the unit, its row of
/// the corridor, `partner_read`), carrying a credential naming a consensus key
/// of the set the path's corridor records (any corridor's, for the set and the
/// unit),
/// whose signature verifies over the request as it is (an empty body), and
/// which nobody has spent. The read is then charged to that key's bucket
/// (`NodeCore::allow_partner_cost`), not to the source's; anything short of
/// that is charged to the source like any read, and the extractor
/// (`CorridorReader`) still verifies and spends the credential.
///
/// **Naming a key is free, so checking the claim is paid for.** The recorded
/// keys are public, and the signature is one curve operation, so a claim is
/// checked only where its source can bear it (`NodeCore::claim_gate`): out
/// of the source's own read tokens, which a claim that fails is charged
/// like any read, or, once those are spent, out of a small allowance only a
/// claim that FAILS takes from. A claim that verifies takes nothing from the
/// source, neither its read tokens nor the allowance, so anonymous traffic
/// from the partner's address, however much, never starves the partner; what
/// can is forged claims from that address, once they have spent the source's
/// tokens and then the allowance, until it refills. A spent signature is
/// turned away before any check. The signature is checked with no lock held.
pub(crate) fn corridor_partner(node: &Node, req: &axum::extract::Request, source: &Source) -> Option<Key> {
    if !has_any_viewer_header(req.headers()) {
        return None;
    }
    let now = now_unix_secs();
    let credential = Credential::parse(req.headers(), now).ok()?;
    credential.check_node(node.holds_key.get()).ok()?;
    let Claim::Key(key) = credential.claim else { return None };
    let path = req.uri().path();
    let read = partner_read(path)?;
    let (facts, gate) = {
        let mut guard = node.lock();
        let core = &mut *guard;
        let records = |c: &edet_state::types::Corridor| c.partner_set.iter().any(|(k, _)| *k == key);
        let corridors = &core.replica.state.corridors;
        let recorded = match read {
            PartnerRead::Corridor(partner) => corridors.get(partner).is_some_and(records),
            PartnerRead::Any => corridors.values().any(records),
        };
        if !recorded || core.seen.holds(&credential.sig.to_bytes()) {
            return None;
        }
        let facts = credential.facts(&core.replica.state).ok()?;
        (facts, core.claim_gate(source))
    };
    if gate == ClaimGate::Shut {
        return None;
    }
    #[cfg(test)]
    {
        node.lock().claims_verified += 1;
    }
    let verified = credential.verify(&facts, req.method().as_str(), request_target(req.uri()), &body_digest(b""));
    if let Ok(verified) = verified {
        // A page's credential is spent by its extractor (`CorridorReader`); a
        // duty's view takes none, so it is spent here, in the partner's share,
        // or a captured one would charge the partner's bucket again.
        if is_partner_duty(path) {
            verified
                .spend(&mut node.lock().seen, Holder::Partner(key), now_unix_secs())
                .ok()?;
        }
        return Some(key);
    }
    if gate == ClaimGate::OnAllowance {
        node.lock().spend_claim_allowance(source);
    }
    None
}

#[async_trait::async_trait]
impl FromRequestParts<Arc<Node>> for CorridorReader {
    type Rejection = ViewerAuthError;

    async fn from_request_parts(parts: &mut Parts, node: &Arc<Node>) -> Result<Self, Self::Rejection> {
        if !has_any_viewer_header(&parts.headers) {
            return Ok(CorridorReader::Anonymous);
        }
        let now = now_unix_secs();
        let credential = Credential::parse(&parts.headers, now)?;
        credential.check_node(node.holds_key.get())?;
        let BodyDigest(body) = *parts.extensions.get::<BodyDigest>().ok_or(ViewerAuthError::BadSignature)?;
        let facts = credential.facts(&node.lock().replica.state)?;
        let verified = credential.verify(&facts, parts.method.as_str(), request_target(&parts.uri), &body)?;
        let partner = corridor_named(parts.uri.path());
        let reader = {
            let mut guard = node.lock();
            let core = &mut *guard;
            let recorded = verified.named_key().filter(|key| {
                partner
                    .and_then(|p| core.replica.state.corridors.get(p))
                    .is_some_and(|c| c.partner_set.iter().any(|(k, _)| k == key))
            });
            if let Some(key) = recorded {
                verified.spend(&mut core.seen, Holder::Partner(key), now)?;
                return Ok(CorridorReader::Partner);
            }
            match verified.admit(&core.replica.state, &mut core.seen, now) {
                Ok((id, key)) => CorridorReader::Party { member: Some(id), key },
                Err(ViewerAuthError::UnattributedKey(key)) => CorridorReader::Party { member: None, key },
                Err(e) => return Err(e),
            }
        };
        if let CorridorReader::Party { key, .. } = &reader {
            SealTo::name(parts, *key);
        }
        Ok(reader)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::replay::SeenSignatures;
    use ed25519_dalek::{Signer, SigningKey};

    /// A fresh nonce per credential, which is what makes two otherwise
    /// identical requests two credentials.
    fn nonce() -> String {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(1);
        format!("{:032x}", N.fetch_add(1, Ordering::Relaxed))
    }

    /// A credential for a request with no body, which is every read.
    fn signed_headers(sk: &SigningKey, member_id: MemberId, method: &str, path: &str, ts: u64) -> HeaderMap {
        signed_headers_over(sk, member_id, method, path, b"", ts)
    }

    fn signed_headers_over(
        sk: &SigningKey,
        member_id: MemberId,
        method: &str,
        path: &str,
        body: &[u8],
        ts: u64,
    ) -> HeaderMap {
        let nonce_hex = nonce();
        // Every state built below is a `State::default()`, whose chain id this is.
        let msg = viewer_auth_message(crate::block::DEV_CHAIN_ID, method, path, &body_digest(body), ts, &nonce_hex);
        let sig = sk.sign(&msg);
        let mut h = HeaderMap::new();
        h.insert(VIEWER_HEADER, member_id.to_string().parse().unwrap());
        let sig_hex: String = sig.to_bytes().iter().map(|b| format!("{b:02x}")).collect();
        h.insert(VIEWER_SIG_HEADER, sig_hex.parse().unwrap());
        h.insert(VIEWER_TS_HEADER, ts.to_string().parse().unwrap());
        h.insert(VIEWER_NONCE_HEADER, nonce_hex.parse().unwrap());
        h
    }

    /// A store nothing else is sharing, so each probe measures its own claim.
    fn seen() -> SeenSignatures {
        Default::default()
    }

    fn genesis_with_key(sk: &SigningKey) -> edet_state::State {
        let mut st = edet_state::State::default();
        st.add_seed_member(vec![sk.verifying_key().to_bytes()], 25_000.0)
            .expect("add member");
        st
    }

    #[test]
    fn valid_signed_request_resolves_the_right_viewer() {
        let sk = SigningKey::from_bytes(&[3u8; 32]);
        let st = genesis_with_key(&sk);
        let h = signed_headers(&sk, 0, "GET", "/members", 1_000);
        let (id, key) =
            verify_signed_headers(&st, &mut seen(), &h, "GET", "/members", b"", 1_000).expect("should verify");
        assert_eq!(id, 0);
        assert_eq!(key, sk.verifying_key().to_bytes());
    }

    #[test]
    fn bad_signature_is_rejected() {
        let sk = SigningKey::from_bytes(&[3u8; 32]);
        let other = SigningKey::from_bytes(&[4u8; 32]);
        let st = genesis_with_key(&sk);
        // Signed by a different key than member 0 holds.
        let h = signed_headers(&other, 0, "GET", "/members", 1_000);
        let err = verify_signed_headers(&st, &mut seen(), &h, "GET", "/members", b"", 1_000).unwrap_err();
        assert_eq!(err, ViewerAuthError::BadSignature);
    }

    #[test]
    fn unknown_member_is_rejected() {
        let sk = SigningKey::from_bytes(&[3u8; 32]);
        let st = genesis_with_key(&sk);
        let h = signed_headers(&sk, 99, "GET", "/members", 1_000);
        let err = verify_signed_headers(&st, &mut seen(), &h, "GET", "/members", b"", 1_000).unwrap_err();
        assert_eq!(err, ViewerAuthError::UnknownMember);
    }

    #[test]
    fn stale_timestamp_is_rejected() {
        let sk = SigningKey::from_bytes(&[3u8; 32]);
        let st = genesis_with_key(&sk);
        let h = signed_headers(&sk, 0, "GET", "/members", 1_000);
        let err = verify_signed_headers(&st, &mut seen(), &h, "GET", "/members", b"", 1_000 + TIMESTAMP_SKEW_SECS + 1)
            .unwrap_err();
        assert_eq!(err, ViewerAuthError::StaleTimestamp);
    }

    #[test]
    fn a_signature_over_a_different_path_does_not_verify_for_this_one() {
        let sk = SigningKey::from_bytes(&[3u8; 32]);
        let st = genesis_with_key(&sk);
        let h = signed_headers(&sk, 0, "GET", "/member/3", 1_000);
        let err = verify_signed_headers(&st, &mut seen(), &h, "GET", "/members", b"", 1_000).unwrap_err();
        assert_eq!(err, ViewerAuthError::BadSignature, "path is inside the signed payload");
    }

    /// **The signed bytes, pinned**: the same three vectors the wallet writes
    /// out (`ui/wallet/src/lib/__tests__/key-proof.test.ts`), so a change to
    /// the message on either side breaks a test on that side; the generated
    /// vectors `just attest-fixture-check` holds the wallet to are the
    /// `attest_fixture` example's `viewer` block.
    #[test]
    fn the_signed_message_is_pinned_byte_for_byte() {
        let nonce = "0123456789abcdef0123456789abcdef";
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(crate::block::hex32(&body_digest(b"")), empty, "a read signs the digest of nothing");
        assert_eq!(
            viewer_auth_message("edet-dev", "GET", "/whois/abc", &body_digest(b""), 1_700_000_000, nonce),
            format!("edet-view-v5\nedet-dev\n\nGET /whois/abc\n{empty}\n1700000000\n{nonce}").into_bytes()
        );
        assert_eq!(
            viewer_auth_message("edet-dev", "GET", "/members?after=500", &body_digest(b""), 1_700_000_000, nonce),
            format!("edet-view-v5\nedet-dev\n\nGET /members?after=500\n{empty}\n1700000000\n{nonce}").into_bytes()
        );
        let draft = "e5f3c793a6f316133268c815a922eceac69fdf000aff7e0462c68f69f0903cf9";
        assert_eq!(
            viewer_auth_message("edet-dev", "POST", "/tx/check", &body_digest(br#"{"draft":1}"#), 1_700_000_000, nonce),
            format!("edet-view-v5\nedet-dev\n\nPOST /tx/check\n{draft}\n1700000000\n{nonce}").into_bytes()
        );
        let node = [0xA1u8; 32];
        assert_eq!(
            viewer_auth_message_for(
                "edet-dev",
                Some(&node),
                "GET",
                "/whois/abc",
                &body_digest(b""),
                1_700_000_000,
                nonce
            ),
            format!("edet-view-v5\nedet-dev\n{}\nGET /whois/abc\n{empty}\n1700000000\n{nonce}", "a1".repeat(32))
                .into_bytes(),
            "a credential for a node names its consensus key on its own line"
        );
    }

    /// **The body is signed with the request.** Bound to the method and target
    /// alone, a dry run's credential verified over any draft a hop put under
    /// it. A credential over one body verifies over that body only: not over
    /// another, and not over none.
    ///
    /// Mutation that bites: leave the digest out of `viewer_auth_message`; the
    /// credential verifies over every body below.
    #[test]
    fn a_signature_over_one_body_does_not_verify_for_another() {
        let sk = SigningKey::from_bytes(&[3u8; 32]);
        let st = genesis_with_key(&sk);
        let asked = br#"{"tx":{"MarkExpired":{"contract":0}}}"#;
        let h = signed_headers_over(&sk, 0, "POST", "/tx/check", asked, 1_000);
        for other in [&br#"{"tx":{"MarkExpired":{"contract":1}}}"#[..], b"", &asked[..asked.len() - 1]] {
            let err = verify_signed_headers(&st, &mut seen(), &h, "POST", "/tx/check", other, 1_000).unwrap_err();
            assert_eq!(err, ViewerAuthError::BadSignature, "{other:?}: the body is inside the signed payload");
        }
        let (id, _) = verify_signed_headers(&st, &mut seen(), &h, "POST", "/tx/check", asked, 1_000)
            .expect("its own body verifies");
        assert_eq!(id, 0);
    }

    /// **The query is signed with the path.** Bound to the path alone, a page
    /// of a listing re-pointed on the wire (`?after=` rewritten) still
    /// verified, and the honest original was then refused as a replay.
    ///
    /// Mutation that bites: verify over `uri.path()` (sign the path alone
    /// here); a credential for one page verifies for every other page.
    #[test]
    fn a_signature_over_one_page_does_not_verify_for_another() {
        let sk = SigningKey::from_bytes(&[3u8; 32]);
        let st = genesis_with_key(&sk);
        let h = signed_headers(&sk, 0, "GET", "/members?after=5", 1_000);
        for other in ["/members?after=500", "/members", "/members?after=5&limit=1"] {
            let err = verify_signed_headers(&st, &mut seen(), &h, "GET", other, b"", 1_000).unwrap_err();
            assert_eq!(err, ViewerAuthError::BadSignature, "{other}: the query is inside the signed payload");
        }
        let (id, _) = verify_signed_headers(&st, &mut seen(), &h, "GET", "/members?after=5", b"", 1_000)
            .expect("its own page verifies");
        assert_eq!(id, 0);
    }

    #[test]
    fn missing_headers_are_malformed_not_a_panic() {
        let sk = SigningKey::from_bytes(&[3u8; 32]);
        let st = genesis_with_key(&sk);
        let err =
            verify_signed_headers(&st, &mut seen(), &HeaderMap::new(), "GET", "/members", b"", 1_000).unwrap_err();
        assert_eq!(err, ViewerAuthError::MalformedHeader);
    }

    // --- key-addressed proofs (the onboarding credential) -------------------

    /// Same shape as `signed_headers`, but naming the KEY instead of a
    /// member id — what a device that has not yet learned its own id sends.
    fn key_headers(sk: &SigningKey, claimed: [u8; 32], method: &str, path: &str, ts: u64) -> HeaderMap {
        // Every state built below is a `State::default()`, whose chain id this is.
        let nonce_hex = nonce();
        let msg = viewer_auth_message(crate::block::DEV_CHAIN_ID, method, path, &body_digest(b""), ts, &nonce_hex);
        let sig = sk.sign(&msg);
        let mut h = HeaderMap::new();
        let hex = |b: &[u8]| -> String { b.iter().map(|x| format!("{x:02x}")).collect() };
        h.insert(VIEWER_KEY_HEADER, hex(&claimed).parse().unwrap());
        h.insert(VIEWER_SIG_HEADER, hex(&sig.to_bytes()).parse().unwrap());
        h.insert(VIEWER_TS_HEADER, ts.to_string().parse().unwrap());
        h.insert(VIEWER_NONCE_HEADER, nonce_hex.parse().unwrap());
        h
    }

    #[test]
    fn a_key_proof_resolves_the_holder_without_being_told_the_member_id() {
        // The whole point: no `x-edet-viewer` anywhere in this request, which
        // is the only state a restoring device can be in.
        let sk = SigningKey::from_bytes(&[3u8; 32]);
        let st = genesis_with_key(&sk);
        let h = key_headers(&sk, sk.verifying_key().to_bytes(), "GET", "/whois/abc", 1_000);
        let (id, key) =
            verify_signed_headers(&st, &mut seen(), &h, "GET", "/whois/abc", b"", 1_000).expect("should verify");
        assert_eq!(id, 0);
        assert_eq!(key, sk.verifying_key().to_bytes());
    }

    #[test]
    fn naming_a_key_you_do_not_hold_proves_nothing() {
        // The impersonation attempt this credential has to refuse: claim the
        // victim's key, sign with your own. Without the private half there is
        // no signature that verifies under the named key.
        let victim = SigningKey::from_bytes(&[3u8; 32]);
        let attacker = SigningKey::from_bytes(&[4u8; 32]);
        let st = genesis_with_key(&victim);
        let h = key_headers(&attacker, victim.verifying_key().to_bytes(), "GET", "/whois/abc", 1_000);
        let err = verify_signed_headers(&st, &mut seen(), &h, "GET", "/whois/abc", b"", 1_000).unwrap_err();
        assert_eq!(err, ViewerAuthError::BadSignature);
    }

    #[test]
    fn a_key_no_member_holds_is_unattributed_rather_than_a_failure() {
        // A freshly created identity waiting for a sponsor. The proof is
        // sound; there is simply nobody it names yet. The extractor turns
        // this into anonymous so the admission poll can keep running.
        let stranger = SigningKey::from_bytes(&[9u8; 32]);
        let st = genesis_with_key(&SigningKey::from_bytes(&[3u8; 32]));
        let h = key_headers(&stranger, stranger.verifying_key().to_bytes(), "GET", "/whois/abc", 1_000);
        let err = verify_signed_headers(&st, &mut seen(), &h, "GET", "/whois/abc", b"", 1_000).unwrap_err();
        assert_eq!(err, ViewerAuthError::UnattributedKey(stranger.verifying_key().to_bytes()));
    }

    #[test]
    fn a_key_proof_is_bound_to_its_path_and_its_clock_like_the_id_form() {
        let sk = SigningKey::from_bytes(&[3u8; 32]);
        let st = genesis_with_key(&sk);
        let pk = sk.verifying_key().to_bytes();

        let h = key_headers(&sk, pk, "GET", "/member/3", 1_000);
        assert_eq!(
            verify_signed_headers(&st, &mut seen(), &h, "GET", "/members", b"", 1_000).unwrap_err(),
            ViewerAuthError::BadSignature,
            "the path is inside the signed payload here too"
        );

        let h = key_headers(&sk, pk, "GET", "/members", 1_000);
        assert_eq!(
            verify_signed_headers(&st, &mut seen(), &h, "GET", "/members", b"", 1_000 + TIMESTAMP_SKEW_SECS + 1)
                .unwrap_err(),
            ViewerAuthError::StaleTimestamp,
            "the replay window is shared, not re-derived"
        );
    }

    #[test]
    fn a_malformed_key_header_never_falls_through_to_the_id_path() {
        // Both headers present, the key one garbage. It must fail rather
        // than quietly resolve via the member id — otherwise a caller could
        // pick which check runs by malforming the stricter one.
        let sk = SigningKey::from_bytes(&[3u8; 32]);
        let st = genesis_with_key(&sk);
        let mut h = signed_headers(&sk, 0, "GET", "/members", 1_000);
        h.insert(VIEWER_KEY_HEADER, "not-hex".parse().unwrap());
        assert_eq!(
            verify_signed_headers(&st, &mut seen(), &h, "GET", "/members", b"", 1_000).unwrap_err(),
            ViewerAuthError::MalformedHeader
        );
    }
}
