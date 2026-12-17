//! **Entry points for the fuzz crate** (`fuzz/`, feature `fuzzing`): thin
//! wrappers over the parsers that are private to this crate, and nothing else.
//!
//! Everything a hostile party's bytes can reach and the crate already exports
//! is fuzzed from `fuzz/` by its own name. What is here is the rest: the
//! viewer credential's chain (`serve::auth`, whose pieces are crate-private
//! because the extractors take them one at a time around the node lock), the
//! corridor service's attestation header, the snapshot file's header and the
//! stored commit certificate. Each wrapper runs the code the node runs, in the
//! order it runs it, and decides nothing of its own.

use axum::http::{HeaderMap, HeaderName, HeaderValue};

use edet_state::types::{Key, MemberId};
use edet_state::State;

use crate::serve::auth::{body_digest, Credential, ViewerAuthError};
use crate::serve::replay::SeenSignatures;

/// What a viewer credential made of a header list, presented twice to one
/// store of spent signatures: the node's answer the first time and the second.
pub type Presented = [Result<(MemberId, Key), ViewerAuthError>; 2];

/// **The viewer credential's whole chain over `headers`**, as `serve::auth`'s
/// extractor runs it: parsed inside its window, held to the node it names
/// (`holds` is the one consensus key this node's ring holds, `None` for a node
/// that validates for nobody), its facts read off `state`, its signature
/// verified over `method target` and the digest of `body`, and the key
/// attributed and the signature spent.
///
/// A header whose name or value is not one HTTP carries is left out, as the
/// server's own parser leaves it out. The credential is presented twice to one
/// store, so the second answer is the node's word on a credential it has
/// already seen.
pub fn viewer_credential(
    state: &State,
    holds: Option<Key>,
    headers: &[(&[u8], &[u8])],
    method: &str,
    target: &str,
    body: &[u8],
    now_secs: u64,
) -> Presented {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        if let (Ok(name), Ok(value)) = (HeaderName::from_bytes(name), HeaderValue::from_bytes(value)) {
            map.append(name, value);
        }
    }
    let holds: Option<crate::attest::HoldsKey> =
        holds.map(|mine| -> crate::attest::HoldsKey { Box::new(move |k| *k == mine) });
    let mut seen = SeenSignatures::default();
    let mut once = || -> Result<(MemberId, Key), ViewerAuthError> {
        let credential = Credential::parse(&map, now_secs)?;
        credential.check_node(holds.as_ref())?;
        let facts = credential.facts(state)?;
        credential
            .verify(&facts, method, target, &body_digest(body))?
            .admit(state, &mut seen, now_secs)
    };
    [once(), once()]
}

/// One attestation header (`<height>.<consensus key hex>.<signature hex>`), as
/// the corridor service reads it off a partner's answer.
pub fn parse_attest(header: &str) -> Option<(u64, Key, [u8; 64])> {
    crate::corridor::parse_attest(header)
}

/// A snapshot file's header read: its height, the shape its header names and
/// the encoded state behind it, the digest checked.
pub struct Snapshot {
    pub height: u64,
    pub shape: Option<u32>,
    pub payload: Vec<u8>,
}

/// A snapshot file's bytes as the store reads them (`Store::read_snapshot_bytes`).
pub fn snapshot_bytes(bytes: &[u8]) -> Result<Snapshot, String> {
    crate::store::parse_snapshot_bytes(bytes)
        .map(|s| Snapshot { height: s.height, shape: s.shape, payload: s.payload })
        .map_err(|e| e.to_string())
}

/// A stored commit certificate (`GetDecidedValues` reads one off the log),
/// read and written back: the bytes the store would keep for it, or why the
/// bytes are not one.
#[cfg(feature = "malachite")]
pub fn commit_certificate(bytes: &[u8]) -> Result<Vec<u8>, String> {
    crate::engine_malachite::decode_commit_certificate(bytes)
        .map(|c| crate::engine_malachite::encode_commit_certificate(&c))
        .map_err(|e| e.to_string())
}
