//! **Who may post to `/p2p/*`: a validator of the set this node's ledger
//! names, by its consensus key's signature over the request.**
//!
//! The gossip routes carry what a validator accepted to every other
//! validator's mempool and pending pool (`driver::broadcast_wire`). Each post
//! carries a credential (`x-edet-p2p-*`): the signer's consensus key, a fresh
//! random nonce, the second it was signed, the recipient's consensus key where
//! the sender has learnt it, and the signature over [`p2p_digest`]. A node
//! admits a post only from a key of the set its ledger names now
//! (`Replica::live_validator_set`, the set that decides the next height, the
//! one `engine_malachite::next_validator_set` builds), never from a key it
//! holds itself, inside the window a member credential has
//! (`auth::TIMESTAMP_SKEW_SECS`), once per key and nonce (`replay::SeenNonces`,
//! a share per validator), and with the signature checked before anything
//! parses the body. There is no shared secret and no admission by address: a
//! token read off the wire, or a source behind a proxy or a NAT, is nobody's
//! signature.
//!
//! **The check is paid for before it is made** (`admit`): naming a key of
//! the set is free and verifying is a curve operation, so a claim is checked
//! only where its source can bear it (`NodeCore::gossip_claim_gate`), out of
//! the source's gossip tokens, which a claim that fails is charged like any
//! request, or past them out of the small allowance of failed claims a read
//! claim takes from too (`CLAIM_ALLOWANCE_CAPACITY`); past both the claim is
//! refused unchecked. A claim that verifies spends neither, and its post is
//! charged to the validator's own bucket (`NodeCore::allow_validator_gossip_cost`).
//!
//! **What binds a post to its recipient.** The digest names the recipient's
//! consensus key where the sender has learnt it from that peer's own attested
//! `/head` (`driver::learn_peer_key`), and a node that does not hold the key a
//! post names refuses it before checking anything else (`Refusal::WrongNode`).
//! Until the sender has learnt it the line is empty, and the post is bound by
//! the chain id and the receiver's own nonce store: replayed to another
//! validator of the same chain inside its window, it is admitted there once,
//! charged to the signer's bucket at that node, and carries an envelope the
//! signer posts to every peer, that node among them, which verifies on its own
//! signatures at the ingress (`driver::submit`) and is a duplicate there.

use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};

use edet_state::attest::push_len_prefixed;
use edet_state::types::Key;

use super::core::{ClaimGate, Source};
use super::driver::Node;
use super::replay::{Admission, Holder};

/// Separates a `/p2p/*` credential from every other message a consensus key
/// signs: the votes, proposals and vote extensions (`engine_context`), an
/// attestation (`ATTEST_DOMAIN`), a proof of possession
/// (`CONSENSUS_KEY_DOMAIN`), a viewer credential (`VIEWER_DOMAIN`) and
/// upstream's validator proof. No tag in the tree is a prefix of another
/// (`engine_context::tests::domain_tags_are_prefix_free`).
pub const P2P_DOMAIN: &[u8] = b"edet-p2p-v1";

/// The signer's consensus key, hex.
pub const P2P_KEY_HEADER: &str = "x-edet-p2p-key";
/// The signature over [`p2p_digest`], hex.
pub const P2P_SIG_HEADER: &str = "x-edet-p2p-sig";
/// The second it was signed, unix.
pub const P2P_TS_HEADER: &str = "x-edet-p2p-ts";
/// Sixteen random bytes, hex: what makes two posts of one envelope two
/// credentials.
pub const P2P_NONCE_HEADER: &str = "x-edet-p2p-nonce";
/// The recipient's consensus key, hex; absent where the sender has not learnt
/// it.
pub const P2P_TO_HEADER: &str = "x-edet-p2p-to";
/// The reason code of a refusal (`Refusal::code`), on the response.
pub const P2P_REFUSED_HEADER: &str = "x-edet-p2p-refused";

/// Every request header a credential carries.
const P2P_HEADERS: [&str; 5] = [P2P_KEY_HEADER, P2P_SIG_HEADER, P2P_TS_HEADER, P2P_NONCE_HEADER, P2P_TO_HEADER];

/// **What a validator signs to post to a peer**: SHA-256 of the domain tag,
/// the chain id behind its length, the recipient's consensus key behind its
/// length (none: a length of zero), the timestamp as a little-endian `u64`,
/// the nonce, the method and the target (path and query as on the wire) each
/// behind its length, and the SHA-256 of the body as it travels. Laid out like
/// `edet_state::attest::attest_digest`.
pub fn p2p_digest(
    chain_id: &str,
    to: Option<&Key>,
    ts: u64,
    nonce: &[u8; 16],
    method: &str,
    target: &str,
    body_digest: &[u8; 32],
) -> [u8; 32] {
    let mut bytes = Vec::with_capacity(P2P_DOMAIN.len() + chain_id.len() + target.len() + 160);
    bytes.extend_from_slice(P2P_DOMAIN);
    push_len_prefixed(&mut bytes, chain_id.as_bytes());
    push_len_prefixed(&mut bytes, to.map_or(&[][..], |k| &k[..]));
    bytes.extend_from_slice(&ts.to_le_bytes());
    bytes.extend_from_slice(nonce);
    push_len_prefixed(&mut bytes, method.as_bytes());
    push_len_prefixed(&mut bytes, target.as_bytes());
    bytes.extend_from_slice(body_digest);
    crate::block::sha256(&bytes)
}

/// **How the driver signs a post without naming the consensus engine**: given
/// a [`p2p_digest`], the consensus key the ledger names for this validator at
/// the height after its head and its signature, or `None` where the ledger
/// names no key this node holds (a follower, a key not staged). Set once by
/// `engine_node` over its `KeyRing`; a node without one posts nothing to
/// `/p2p/*` (`driver::broadcast_wire`).
pub type Signer = Box<dyn Fn(&[u8; 32]) -> Option<(Key, [u8; 64])> + Send + Sync>;

/// **The headers of a post signed by `sign`**, for `method target` over
/// `body`, on `chain_id`, to `to` where it is known; `None` where this node
/// signs nothing or has no randomness for a nonce.
pub(crate) fn sign_post(
    sign: &Signer,
    chain_id: &str,
    to: Option<&Key>,
    method: &str,
    target: &str,
    body: &[u8],
    now: u64,
) -> Option<Vec<(&'static str, String)>> {
    let mut nonce = [0u8; 16];
    getrandom::getrandom(&mut nonce).ok()?;
    let digest = p2p_digest(chain_id, to, now, &nonce, method, target, &super::auth::body_digest(body));
    let (key, sig) = sign(&digest)?;
    let mut headers = vec![
        (P2P_KEY_HEADER, hex(&key)),
        (P2P_SIG_HEADER, hex(&sig)),
        (P2P_TS_HEADER, now.to_string()),
        (P2P_NONCE_HEADER, hex(&nonce)),
    ];
    if let Some(to) = to {
        headers.push((P2P_TO_HEADER, hex(to)));
    }
    Some(headers)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != 2 * N || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; N];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// **Why a post was refused**, each with its status and the code the
/// response carries (`P2P_REFUSED_HEADER`, and `refused` in the body).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// No credential at all.
    NoCredential,
    /// A credential header is missing or does not read.
    Malformed,
    /// Signed more than `auth::TIMESTAMP_SKEW_SECS` from this node's clock,
    /// either way.
    Stale,
    /// The key it names is no validator of the set this ledger names now.
    NotInSet,
    /// The key it names is one this node holds: its own post, reflected.
    OwnKey,
    /// It names a recipient whose key this node does not hold.
    WrongNode,
    /// The signature does not verify over this request on this chain.
    BadSignature,
    /// This key and nonce were admitted already inside the window.
    Replayed,
    /// The source has neither gossip tokens nor failed claims left: the
    /// claim was not checked.
    Unchecked,
    /// The validator's own gossip bucket is spent; the post is not spent.
    Rate,
    /// The validator's share of the replay window is full; the post is not
    /// spent.
    Saturated,
}

impl Refusal {
    /// Every refusal, in the order `RefusalLog` counts them.
    pub const ALL: [Refusal; 11] = [
        Refusal::NoCredential,
        Refusal::Malformed,
        Refusal::Stale,
        Refusal::NotInSet,
        Refusal::OwnKey,
        Refusal::WrongNode,
        Refusal::BadSignature,
        Refusal::Replayed,
        Refusal::Unchecked,
        Refusal::Rate,
        Refusal::Saturated,
    ];

    /// The reason code a refusal carries.
    pub fn code(self) -> &'static str {
        match self {
            Refusal::NoCredential => "p2p-no-credential",
            Refusal::Malformed => "p2p-malformed",
            Refusal::Stale => "p2p-stale",
            Refusal::NotInSet => "p2p-not-in-set",
            Refusal::OwnKey => "p2p-own-key",
            Refusal::WrongNode => "p2p-wrong-node",
            Refusal::BadSignature => "p2p-bad-signature",
            Refusal::Replayed => "p2p-replayed",
            Refusal::Unchecked => "p2p-unchecked",
            Refusal::Rate => "p2p-rate",
            Refusal::Saturated => "p2p-saturated",
        }
    }

    fn sentence(self) -> &'static str {
        match self {
            Refusal::NoCredential => "a /p2p/ post is signed by a validator's consensus key, and this one is not",
            Refusal::Malformed => "a /p2p/ credential header is missing or does not read",
            Refusal::Stale => "the /p2p/ credential's timestamp is outside the 60-second window",
            Refusal::NotInSet => "the key that signed this /p2p/ post is no validator of the set this ledger names",
            Refusal::OwnKey => "this /p2p/ post is signed by a key this node holds",
            Refusal::WrongNode => "this /p2p/ post is signed for another node",
            Refusal::BadSignature => "the /p2p/ signature does not verify over this request on this chain",
            Refusal::Replayed => "this /p2p/ credential was presented already",
            Refusal::Unchecked => "too many /p2p/ posts from this source that no validator signed",
            Refusal::Rate => "this validator's /p2p/ budget is spent",
            Refusal::Saturated => "this validator has posted more inside one window than its share holds",
        }
    }

    fn status(self) -> StatusCode {
        match self {
            Refusal::NotInSet | Refusal::OwnKey | Refusal::WrongNode => StatusCode::FORBIDDEN,
            Refusal::Unchecked | Refusal::Rate | Refusal::Saturated => StatusCode::TOO_MANY_REQUESTS,
            _ => StatusCode::UNAUTHORIZED,
        }
    }

    fn index(self) -> usize {
        Refusal::ALL.iter().position(|r| *r == self).unwrap_or(0)
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        (
            self.status(),
            [(P2P_REFUSED_HEADER, self.code())],
            axum::Json(serde_json::json!({ "error": self.sentence(), "refused": self.code() })),
        )
            .into_response()
    }
}

/// **The refusals a node has answered on `/p2p/*`, by reason**, said through
/// `say!` at each power of two of a reason's count: a flood is a few lines,
/// and a reason that starts is seen at its first.
#[derive(Default)]
pub struct RefusalLog([std::sync::atomic::AtomicU64; Refusal::ALL.len()]);

impl RefusalLog {
    pub(crate) fn note(&self, why: Refusal, from: std::net::IpAddr) {
        let n = self.0[why.index()].fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        if n.is_power_of_two() {
            say!("p2p: {n} post(s) refused as {} ({}), the last from {from}", why.code(), why.sentence());
        }
    }

    /// How many posts were refused for `why`.
    #[cfg(test)]
    pub(crate) fn count(&self, why: Refusal) -> u64 {
        self.0[why.index()].load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// A credential as its headers carry it, parsed and inside its window.
struct Credential {
    key: Key,
    sig: [u8; 64],
    ts: u64,
    nonce: [u8; 16],
    to: Option<Key>,
}

impl Credential {
    /// Parse the headers and check the window. No ledger, no curve.
    fn parse(headers: &HeaderMap, now: u64) -> Result<Credential, Refusal> {
        if !P2P_HEADERS.iter().any(|h| headers.contains_key(*h)) {
            return Err(Refusal::NoCredential);
        }
        let get = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).ok_or(Refusal::Malformed);
        let key = unhex::<32>(get(P2P_KEY_HEADER)?).ok_or(Refusal::Malformed)?;
        let sig = unhex::<64>(get(P2P_SIG_HEADER)?).ok_or(Refusal::Malformed)?;
        let ts: u64 = get(P2P_TS_HEADER)?.parse().map_err(|_| Refusal::Malformed)?;
        let nonce = unhex::<16>(get(P2P_NONCE_HEADER)?).ok_or(Refusal::Malformed)?;
        let to = match headers.get(P2P_TO_HEADER) {
            None => None,
            Some(v) => Some(v.to_str().ok().and_then(unhex::<32>).ok_or(Refusal::Malformed)?),
        };
        if now.abs_diff(ts) > super::auth::TIMESTAMP_SKEW_SECS {
            return Err(Refusal::Stale);
        }
        Ok(Credential { key, sig, ts, nonce, to })
    }
}

/// **Admit a post to `/p2p/*`, or say why not**, ahead of everything that
/// reads its body (`http::read_rate_limit`): `method target` over the body
/// whose digest is `body`, from `source`, priced `cost` (`http::read_cost`),
/// at `now`. `Ok` is the validator's key, its post charged to its own bucket
/// and its nonce spent.
///
/// In this order, so what costs nothing is asked first and the curve
/// operation is paid for before it runs: the headers and the window; the key
/// this node holds, the recipient it names; the set the ledger names now and
/// the store of what was spent; the gate the source's tokens and allowance
/// keep (`NodeCore::gossip_claim_gate`); the signature, with no lock held;
/// then the validator's bucket and the nonce, under the lock. A refusal before
/// the signature is checked is charged to the source's gossip bucket, and the
/// answer is `Unchecked` where that bucket cannot pay; a signature that fails
/// is charged to the source's tokens where the gate was open on them, else to
/// its allowance.
#[allow(clippy::too_many_arguments)]
pub(crate) fn admit(
    node: &Node,
    method: &str,
    target: &str,
    headers: &HeaderMap,
    body: &[u8; 32],
    source: &Source,
    cost: f64,
    now: u64,
) -> Result<Key, Refusal> {
    let cheap = |why: Refusal| -> Refusal {
        if node.lock().allow_gossip_cost(source, cost) {
            why
        } else {
            Refusal::Unchecked
        }
    };
    let credential = Credential::parse(headers, now).map_err(cheap)?;
    let holds = node.holds_key.get();
    if holds.is_some_and(|h| h(&credential.key)) {
        return Err(cheap(Refusal::OwnKey));
    }
    if let Some(to) = &credential.to {
        if !holds.is_some_and(|h| h(to)) {
            return Err(cheap(Refusal::WrongNode));
        }
    }
    let looked = {
        let mut guard = node.lock();
        let core = &mut *guard;
        let st = &core.replica.state;
        let named = st
            .validators
            .iter()
            .any(|(id, &power)| power > 0 && st.members.get(id).and_then(|m| m.consensus_key) == Some(credential.key));
        if !named {
            Err(Refusal::NotInSet)
        } else if core.gossip_seen.holds(&(credential.key, credential.nonce)) {
            Err(Refusal::Replayed)
        } else {
            Ok((st.chain_id.clone(), core.gossip_claim_gate(source)))
        }
    };
    let (chain_id, gate) = looked.map_err(cheap)?;
    if gate == ClaimGate::Shut {
        return Err(Refusal::Unchecked);
    }
    #[cfg(test)]
    {
        node.lock().reads.claim_verified();
    }
    let digest = p2p_digest(&chain_id, credential.to.as_ref(), credential.ts, &credential.nonce, method, target, body);
    if !super::pending::ed25519_verify(&credential.key, &digest, &credential.sig) {
        let mut core = node.lock();
        match gate {
            ClaimGate::Open => {
                core.allow_gossip_cost(source, cost);
            }
            ClaimGate::OnAllowance => core.spend_claim_allowance(source),
            ClaimGate::Shut => {}
        }
        return Err(Refusal::BadSignature);
    }
    let mut core = node.lock();
    if !core.allow_validator_gossip_cost(&credential.key, cost) {
        return Err(Refusal::Rate);
    }
    let spent = core.gossip_seen.admit(
        (credential.key, credential.nonce),
        Holder::Validator(credential.key),
        credential.ts,
        now,
        super::auth::TIMESTAMP_SKEW_SECS,
    );
    match spent {
        Admission::Fresh => Ok(credential.key),
        Admission::Replayed => {
            core.refund_validator_gossip(&credential.key, cost);
            Err(Refusal::Replayed)
        }
        Admission::Full => {
            core.refund_validator_gossip(&credential.key, cost);
            Err(Refusal::Saturated)
        }
    }
}

/// **The mark `admit` leaves on a post it admitted**, which the gossip
/// routes require (`http::p2p_guard`): a `/p2p/*` handler runs only behind a
/// verified signature, whatever the layers around it come to be.
#[derive(Clone, Copy)]
pub(crate) struct Admitted;

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer as _, SigningKey};

    use crate::block::{dev_consensus_secret, DEV_CHAIN_ID};
    use crate::serve::auth::{body_digest, TIMESTAMP_SKEW_SECS};
    use crate::serve::core::{source_key, CLAIM_ALLOWANCE_CAPACITY, GOSSIP_BUCKET_CAPACITY};
    use crate::serve::{dev_genesis, Config};

    const NOW: u64 = 1_700_000_000;
    const TARGET: &str = "/p2p/tx";
    const BODY: &[u8] = br#"{"kind":"Tx","tx":{}}"#;

    fn config() -> Config {
        Config {
            index: 0,
            listen_port: 0,
            peers: vec![],
            allow_unsigned: false,
            data_dir: None,
            snapshot_interval: 0,
            prune_margin_blocks: crate::replica::DEFAULT_PRUNE_MARGIN_BLOCKS,
            bind_all: false,
            cors_ports: vec![],
            trust_forwarded_for: false,
            ipv6_source_prefix: crate::serve::DEFAULT_IPV6_SOURCE_PREFIX,
            ipv6_coarse_factor: crate::serve::COARSE_SOURCE_FACTOR,
            dry_run_permits: 1,
            recovered_from: None,
        }
    }

    /// Validator 0's node of a five-validator dev chain: it holds validator
    /// 0's consensus key and no other, its limiters frozen.
    fn node() -> std::sync::Arc<Node> {
        let node = Node::new(config(), dev_genesis(5));
        let own = SigningKey::from_bytes(&dev_consensus_secret(0)).verifying_key().to_bytes();
        let _ = node.holds_key.set(Box::new(move |k| *k == own));
        node.lock().freeze_limiters();
        node
    }

    fn validator(id: u8) -> SigningKey {
        SigningKey::from_bytes(&dev_consensus_secret(id))
    }

    fn source() -> Source {
        source_key("198.51.100.7".parse().unwrap(), 64)
    }

    /// What a post's headers say, as a sender writes them: the key it names,
    /// the key that signs, and every field of the digest.
    struct Post {
        named: Key,
        signer: SigningKey,
        chain: &'static str,
        to: Option<Key>,
        ts: u64,
        nonce: [u8; 16],
        method: &'static str,
        target: &'static str,
        body: &'static [u8],
    }

    impl Post {
        fn by(id: u8) -> Post {
            let signer = validator(id);
            Post {
                named: signer.verifying_key().to_bytes(),
                signer,
                chain: DEV_CHAIN_ID,
                to: None,
                ts: NOW,
                nonce: fresh(),
                method: "POST",
                target: TARGET,
                body: BODY,
            }
        }

        fn headers(&self) -> HeaderMap {
            let digest = p2p_digest(
                self.chain,
                self.to.as_ref(),
                self.ts,
                &self.nonce,
                self.method,
                self.target,
                &body_digest(self.body),
            );
            let sig = self.signer.sign(&digest).to_bytes();
            let mut h = HeaderMap::new();
            h.insert(P2P_KEY_HEADER, hex(&self.named).parse().unwrap());
            h.insert(P2P_SIG_HEADER, hex(&sig).parse().unwrap());
            h.insert(P2P_TS_HEADER, self.ts.to_string().parse().unwrap());
            h.insert(P2P_NONCE_HEADER, hex(&self.nonce).parse().unwrap());
            if let Some(to) = &self.to {
                h.insert(P2P_TO_HEADER, hex(to).parse().unwrap());
            }
            h
        }
    }

    fn fresh() -> [u8; 16] {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(1);
        crate::block::counter_nonce(N.fetch_add(1, Ordering::Relaxed))
    }

    /// The post as it arrives: `POST /p2p/tx` over `BODY`.
    fn arrive(node: &Node, h: &HeaderMap) -> Result<Key, Refusal> {
        arrive_as(node, h, "POST", TARGET, BODY)
    }

    fn arrive_as(node: &Node, h: &HeaderMap, method: &str, target: &str, body: &[u8]) -> Result<Key, Refusal> {
        admit(node, method, target, h, &body_digest(body), &source(), 1.0, NOW)
    }

    /// **A post a validator of the set signed is admitted**, charged to that
    /// validator's own bucket and to none of its source's, and bound to this
    /// node where it names it.
    #[test]
    fn a_post_a_validator_signed_is_admitted() {
        let node = node();
        assert_eq!(arrive(&node, &Post::by(1).headers()), Ok(validator(1).verifying_key().to_bytes()));
        let mut bound = Post::by(2);
        bound.to = Some(validator(0).verifying_key().to_bytes());
        assert_eq!(arrive(&node, &bound.headers()), Ok(validator(2).verifying_key().to_bytes()));
        let mut core = node.lock();
        assert!(
            core.allow_gossip_cost(&source(), GOSSIP_BUCKET_CAPACITY),
            "a verified post spends nothing of its source's bucket"
        );
        assert_eq!(core.gossip_seen.len(), 2, "and its nonce is spent");
    }

    /// **Every clause of the credential refuses on its own.** Each post below
    /// is the valid one with one thing changed, and each is refused with its
    /// own reason.
    ///
    /// Mutations that bite, one clause each: drop the `holds` check on the
    /// signer (the own key is admitted), drop the set lookup (a stranger is
    /// admitted), drop the window check (a stale post is admitted), take the
    /// chain id, the method, the target or the body out of `p2p_digest` (the
    /// post changed there verifies), drop the `gossip_seen.holds` and the
    /// spend (the replay is admitted).
    #[test]
    fn each_clause_of_the_credential_refuses() {
        let node = node();
        let none = HeaderMap::new();
        assert_eq!(arrive(&node, &none), Err(Refusal::NoCredential), "no credential");

        let mut stranger = Post::by(1);
        stranger.signer = SigningKey::from_bytes(&[0x5A; 32]);
        stranger.named = stranger.signer.verifying_key().to_bytes();
        assert_eq!(arrive(&node, &stranger.headers()), Err(Refusal::NotInSet), "a key outside the set");

        assert_eq!(arrive(&node, &Post::by(0).headers()), Err(Refusal::OwnKey), "this node's own key");

        let mut chain = Post::by(1);
        chain.chain = "edet-elsewhere";
        assert_eq!(arrive(&node, &chain.headers()), Err(Refusal::BadSignature), "another chain id");

        let mut stale = Post::by(1);
        stale.ts = NOW - TIMESTAMP_SKEW_SECS - 1;
        assert_eq!(arrive(&node, &stale.headers()), Err(Refusal::Stale), "a stale timestamp");
        let mut future = Post::by(1);
        future.ts = NOW + TIMESTAMP_SKEW_SECS + 1;
        assert_eq!(arrive(&node, &future.headers()), Err(Refusal::Stale), "a future timestamp");
        let mut edge = Post::by(1);
        edge.ts = NOW - TIMESTAMP_SKEW_SECS;
        assert!(arrive(&node, &edge.headers()).is_ok(), "the window's edge is inside it");

        let once = Post::by(1).headers();
        assert!(arrive(&node, &once).is_ok());
        assert_eq!(arrive(&node, &once), Err(Refusal::Replayed), "a replayed nonce");
        let mut resigned = Post::by(1);
        resigned.nonce = unhex::<16>(once.get(P2P_NONCE_HEADER).unwrap().to_str().unwrap()).unwrap();
        resigned.ts = NOW - 1;
        assert_eq!(arrive(&node, &resigned.headers()), Err(Refusal::Replayed), "the same nonce signed again");

        let h = Post::by(1).headers();
        assert_eq!(
            arrive_as(&node, &h, "POST", TARGET, br#"{"kind":"Tx","tx":{"x":1}}"#),
            Err(Refusal::BadSignature),
            "a body changed after signing"
        );
        assert_eq!(
            arrive_as(&node, &h, "POST", "/p2p/pending-sign", BODY),
            Err(Refusal::BadSignature),
            "a target changed after signing"
        );
        assert_eq!(
            arrive_as(&node, &h, "PUT", TARGET, BODY),
            Err(Refusal::BadSignature),
            "a method changed after signing"
        );
        assert!(arrive(&node, &h).is_ok(), "and the post as it was signed is admitted");

        let mut other = Post::by(1);
        other.signer = validator(2);
        assert_eq!(
            arrive(&node, &other.headers()),
            Err(Refusal::BadSignature),
            "another validator's signature over the same digest"
        );

        let mut elsewhere = Post::by(1);
        elsewhere.to = Some(validator(3).verifying_key().to_bytes());
        assert_eq!(arrive(&node, &elsewhere.headers()), Err(Refusal::WrongNode), "signed for another node");

        let mut malformed = Post::by(1).headers();
        malformed.insert(P2P_SIG_HEADER, "zz".parse().unwrap());
        assert_eq!(arrive(&node, &malformed), Err(Refusal::Malformed));
    }

    /// **A key retired from the set posts nothing**: a validator whose power
    /// a vote took to zero, or one the ledger no longer names, is refused at
    /// the next post.
    #[test]
    fn a_key_the_set_no_longer_names_is_refused() {
        let node = node();
        assert!(arrive(&node, &Post::by(3).headers()).is_ok());
        node.lock().replica.state.validators.remove(&3);
        assert_eq!(arrive(&node, &Post::by(3).headers()), Err(Refusal::NotInSet));
    }

    /// **A forged claim is paid for before it is checked, and past a few is
    /// not checked at all.** A source that spent its gossip tokens on junk
    /// has its forged claims checked out of the allowance of failed claims,
    /// one each, and once that is spent a claim is refused unchecked: the
    /// verification count stops. A validator's real post from the same
    /// source is refused with it then, since nothing tells it from a forgery
    /// before the check; the validator's own budget is untouched.
    ///
    /// Mutation that bites: ask nothing of the gate before verifying (or
    /// treat `Shut` as `OnAllowance`); every forged claim is verified.
    #[test]
    fn a_spent_source_has_its_forged_claims_refused_unchecked() {
        let node = node();
        assert!(node.lock().allow_gossip_cost(&source(), GOSSIP_BUCKET_CAPACITY));
        let forged = || {
            let mut p = Post::by(1);
            p.signer = SigningKey::from_bytes(&[0x66; 32]);
            p.headers()
        };
        let verified_before = node.lock().reads.claims_verified();
        let allowance = CLAIM_ALLOWANCE_CAPACITY as u64;
        for i in 0..allowance {
            assert_eq!(arrive(&node, &forged()), Err(Refusal::BadSignature), "claim {i} is checked on the allowance");
        }
        assert_eq!(node.lock().reads.claims_verified(), verified_before + allowance);
        for _ in 0..100 {
            assert_eq!(arrive(&node, &forged()), Err(Refusal::Unchecked));
        }
        assert_eq!(node.lock().reads.claims_verified(), verified_before + allowance, "and then none is");
        assert_eq!(arrive(&node, &Post::by(1).headers()), Err(Refusal::Unchecked));
        assert!(node
            .lock()
            .allow_validator_gossip_cost(&validator(1).verifying_key().to_bytes(), GOSSIP_BUCKET_CAPACITY));
    }

    /// **Junk that names nobody's key spends its source's bucket**, and a
    /// source that spent it is told so unchecked.
    #[test]
    fn junk_spends_its_sources_bucket() {
        let node = node();
        let cost = GOSSIP_BUCKET_CAPACITY / 4.0;
        let junk = || admit(&node, "POST", TARGET, &HeaderMap::new(), &[0; 32], &source(), cost, NOW);
        for _ in 0..4 {
            assert_eq!(junk(), Err(Refusal::NoCredential));
        }
        assert_eq!(junk(), Err(Refusal::Unchecked));
    }

    /// **A validator's posts spend its own bucket, and a spent bucket refuses
    /// its posts without spending them**: the same credential is admitted
    /// once the bucket has room.
    ///
    /// Mutation that bites: spend the nonce before charging the bucket; the
    /// retry reads as a replay.
    #[test]
    fn a_validators_spent_bucket_refuses_its_post_unspent() {
        let node = node();
        let key = validator(4).verifying_key().to_bytes();
        assert!(node.lock().allow_validator_gossip_cost(&key, GOSSIP_BUCKET_CAPACITY));
        let h = Post::by(4).headers();
        assert_eq!(arrive(&node, &h), Err(Refusal::Rate));
        node.lock().refund_validator_gossip(&key, 1.0);
        assert_eq!(arrive(&node, &h), Ok(key), "the refused credential was not spent");
    }

    /// **The digest is pinned**, field by field, so a sender and a receiver of
    /// two builds that disagree about it fail here first.
    #[test]
    fn the_digest_is_laid_out_as_documented() {
        let to = [0xC3u8; 32];
        let nonce = [0x0Fu8; 16];
        let body = body_digest(BODY);
        let mut bytes = b"edet-p2p-v1".to_vec();
        bytes.extend_from_slice(&(DEV_CHAIN_ID.len() as u64).to_le_bytes());
        bytes.extend_from_slice(DEV_CHAIN_ID.as_bytes());
        bytes.extend_from_slice(&32u64.to_le_bytes());
        bytes.extend_from_slice(&to);
        bytes.extend_from_slice(&NOW.to_le_bytes());
        bytes.extend_from_slice(&nonce);
        bytes.extend_from_slice(&4u64.to_le_bytes());
        bytes.extend_from_slice(b"POST");
        bytes.extend_from_slice(&(TARGET.len() as u64).to_le_bytes());
        bytes.extend_from_slice(TARGET.as_bytes());
        bytes.extend_from_slice(&body);
        assert_eq!(
            p2p_digest(DEV_CHAIN_ID, Some(&to), NOW, &nonce, "POST", TARGET, &body),
            crate::block::sha256(&bytes)
        );
        assert_ne!(
            p2p_digest(DEV_CHAIN_ID, Some(&to), NOW, &nonce, "POST", TARGET, &body),
            p2p_digest(DEV_CHAIN_ID, None, NOW, &nonce, "POST", TARGET, &body),
            "the recipient is in the digest"
        );
    }
}
