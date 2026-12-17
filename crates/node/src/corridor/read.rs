//! Reading a partner's answers: the signed read, its credential, the assembly of
//! a page from the keys that vouched for it, and the refusals a read can end in.

use std::collections::{BTreeMap, BTreeSet};

use edet_state::attest::attest_digest;
use edet_state::corridor::{verify_evidence_at, Quorum};
use edet_state::errors::{Code, ET_COR_EVIDENCE};
use edet_state::types::{Evidence, Key};

use crate::block::{hex32, unhex32};

use super::MAX_ANSWER_BYTES;

// ---------------------------------------------------------------- reading --

/// One validator's answer to a read: the height it signed at, its consensus
/// key, its signature and the body it served.
#[derive(Clone, Debug)]
pub struct Answer {
    pub height: u64,
    pub key: Key,
    pub signature: [u8; 64],
    pub body: Vec<u8>,
}

/// Why evidence was not assembled: the ledger's code for it and the reason in
/// words, as logged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: Code,
    pub reason: String,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.code, self.reason)
    }
}

/// The attestations that signed one body, by key: the height each was signed
/// at and its signature.
type Signed = BTreeMap<Key, (u64, [u8; 64])>;

pub(super) fn refusal(reason: impl Into<String>) -> Refusal {
    Refusal { code: ET_COR_EVIDENCE, reason: reason.into() }
}

/// **Evidence from what the partner's validators answered**, or why not.
///
/// `set` is the set the ledger records for the partner, `path` the path asked
/// (exactly as sent) and `nonce` the one the request carried. Each answer is
/// first held to what the ledger would hold it to: a key in the recorded set,
/// and a signature that verifies over the attestation message for `(partner,
/// its height, path, nonce, body)`. An answer that fails either is set aside
/// and named, and does not spoil the others: one lying node among the
/// partner's is a fault to report and not a veto. **The rest are grouped by
/// the exact bytes they signed and by nothing else**: each attestation keeps
/// the height its own node answered at, and the state counts them together
/// with the smallest as the height the body held at (`height_min`), so a node
/// a few blocks behind still vouches for what the others served. A key heard
/// twice for one body keeps its highest height. The group with the most power
/// is taken, and `corridor::verify_evidence_at` has the last word at `quorum`,
/// which is the check `apply` makes again.
pub fn assemble(
    partner: &str,
    set: &[(Key, u64)],
    path: &str,
    nonce: &[u8; 16],
    answers: Vec<Answer>,
    quorum: Quorum,
) -> Result<Evidence, Refusal> {
    use ed25519_dalek::{Signature, VerifyingKey};
    let total: u128 = set.iter().map(|&(_, p)| p as u128).sum();
    let mut set_aside: Vec<String> = Vec::new();
    // body -> the attestations that signed exactly those bytes, each with the
    // height it was signed at.
    let mut groups: BTreeMap<Vec<u8>, Signed> = BTreeMap::new();
    for a in answers {
        if !set.iter().any(|(k, _)| *k == a.key) {
            set_aside.push(format!("{} is not in the recorded set", hex32(&a.key)));
            continue;
        }
        let digest = attest_digest(partner, a.height, "GET", path, nonce, &a.body);
        let holds = VerifyingKey::from_bytes(&a.key)
            .and_then(|vk| vk.verify_strict(&digest, &Signature::from_bytes(&a.signature)))
            .is_ok();
        if !holds {
            set_aside.push(format!("{}'s signature does not verify", hex32(&a.key)));
            continue;
        }
        let group = groups.entry(a.body).or_default();
        if group.get(&a.key).is_none_or(|&(height, _)| height < a.height) {
            group.insert(a.key, (a.height, a.signature));
        }
    }
    let power_of = |g: &Signed| -> u128 {
        g.keys()
            .map(|key| set.iter().find(|(k, _)| k == key).map_or(0, |&(_, p)| p as u128))
            .sum()
    };
    let best = groups.into_iter().max_by_key(|(_, g)| power_of(g));
    let Some((body, group)) = best else {
        let why =
            if set_aside.is_empty() { "no validator attested the answer".to_string() } else { set_aside.join("; ") };
        return Err(refusal(why));
    };
    let power = power_of(&group);
    // **The smallest prefix, by power, that clears the quorum**: the
    // attestations a transaction carries are curve operations for every voter
    // and bytes in every block, so the strongest validators go in until the
    // bar is cleared and no further, the later height first between equals,
    // since the smallest height counted is the one a set or a unit update must
    // carry past the record. A group that never clears it is carried whole, so
    // the refusal below says what it had.
    let mut by_power: Vec<(Key, (u64, [u8; 64]))> = group.into_iter().collect();
    let weight = |key: &Key| set.iter().find(|(k, _)| k == key).map_or(0, |&(_, p)| p as u128);
    by_power.sort_by(|a, b| weight(&b.0).cmp(&weight(&a.0)).then(b.1 .0.cmp(&a.1 .0)).then(a.0.cmp(&b.0)));
    let mut taken = 0u128;
    let keep = by_power
        .iter()
        .position(|(key, _)| {
            taken += weight(key);
            quorum.clears(taken, total)
        })
        .map_or(by_power.len(), |i| i + 1);
    by_power.truncate(keep);
    by_power.sort_by_key(|a| a.0);
    let attestations = by_power
        .into_iter()
        .map(|(key, (height, signature))| (key, height, signature))
        .collect();
    let evidence = Evidence { path: path.to_string(), body, nonce: *nonce, attestations };
    match verify_evidence_at(partner, set, path, &evidence, quorum) {
        Ok(_) => Ok(evidence),
        Err(e) => {
            let bar = match quorum {
                Quorum::Third => "more than a third",
                Quorum::TwoThirds => "more than two thirds",
            };
            // No height in the line: it moves every block, and a refusal that
            // stays the same is said once (`Service::report`).
            let mut reason =
                format!("{power} of {total} recorded power attested the same bytes, and the ledger needs {bar}");
            if !set_aside.is_empty() {
                reason.push_str(&format!(" (set aside: {})", set_aside.join("; ")));
            }
            Err(Refusal { code: e.0, reason })
        }
    }
}

/// **The answers a set or a unit update could count, and the validators that
/// answered too far back to be counted**, named.
///
/// The ledger compares the SMALLEST height an update's evidence carries with
/// the height it recorded (`corridor::height_min`), and refuses the whole
/// update where it is not past it (`ET-COR-010`, `ET-COR-013`). So an answer
/// attested at or below `floor`, the recorded height, can only spoil the
/// evidence it stands in, and it is taken out BEFORE the answers are grouped
/// and the prefix chosen (`assemble`): a strong validator that lags would
/// otherwise go into the prefix first, by power, and turn evidence the newer
/// answers clear the quorum with into an update the ledger refuses. The keys
/// returned are the recorded validators whose signature over such an answer
/// verifies, each once; an answer that does not verify is left to `assemble`,
/// which names it.
pub fn set_aside_stale(
    partner: &str,
    set: &[(Key, u64)],
    path: &str,
    nonce: &[u8; 16],
    answers: Vec<Answer>,
    floor: u64,
) -> (Vec<Answer>, Vec<Key>) {
    use ed25519_dalek::{Signature, VerifyingKey};
    let (mut kept, mut stale) = (Vec::with_capacity(answers.len()), BTreeSet::new());
    for a in answers {
        if a.height > floor {
            kept.push(a);
            continue;
        }
        let digest = attest_digest(partner, a.height, "GET", path, nonce, &a.body);
        let holds = set.iter().any(|(k, _)| *k == a.key)
            && VerifyingKey::from_bytes(&a.key)
                .and_then(|vk| vk.verify_strict(&digest, &Signature::from_bytes(&a.signature)))
                .is_ok();
        if holds {
            stale.insert(a.key);
        } else {
            kept.push(a);
        }
    }
    (kept, stale.into_iter().collect())
}

/// What asking a partner's URLs for one path found.
#[derive(Debug)]
pub(super) enum Asked {
    /// No URL answered with a record and at least one said 404: the partner
    /// has no such record yet. The normal answer to "is there a send number
    /// `n`?". `faults` are the URLs that failed beside it, if any, and are
    /// said once for the number.
    Absent { faults: Vec<String> },
    /// The answers that carried an attestation, and every fault met, named.
    Heard { answers: Vec<Answer>, faults: Vec<String> },
}

/// One attestation header: `<height>.<consensus key hex>.<signature hex>`.
pub(crate) fn parse_attest(header: &str) -> Option<(u64, Key, [u8; 64])> {
    let mut parts = header.split('.');
    let (height, key, sig) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || sig.len() != 128 || !sig.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut signature = [0u8; 64];
    for (i, byte) in signature.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&sig[2 * i..2 * i + 2], 16).ok()?;
    }
    Some((height.parse().ok()?, unhex32(key)?, signature))
}

/// **A read of a partner signed as this validator** (`serve::auth`'s
/// key-addressed credential): the consensus key the ledger names for this
/// node, its signature over `serve::viewer_auth_message` for the partner's
/// chain, `GET`, the path and an empty body, the second it was made and its
/// own nonce. One credential is good once at each of the partner's nodes, so
/// one read of one path sends the same to every URL.
#[derive(Clone)]
pub(super) struct ReadCredential {
    pub(super) key: Key,
    pub(super) signature: [u8; 64],
    pub(super) ts: u64,
    pub(super) nonce_hex: String,
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Real wall-clock seconds, the clock a credential's window is checked on
/// (`serve::auth`), never the consensus clock a harness shifts.
pub(super) fn wall_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Read `path` from one URL with `nonce`, bounded in time (the client's) and in
/// bytes, and signed with `credential` where there is one. `Ok(None)` is a 404.
/// An answer carries the attestation of the key the partner's ledger names now
/// and those of the keys its validator rotated from (`attest::PRIOR_HEADER`),
/// one `Answer` each over the one body.
async fn read_one(
    client: &reqwest::Client,
    url: &str,
    path: &str,
    nonce: &[u8; 16],
    credential: Option<&ReadCredential>,
) -> Result<Option<Vec<Answer>>, String> {
    let mut req = client
        .get(format!("{}{path}", url.trim_end_matches('/')))
        .header(crate::attest::NONCE_HEADER, hex(nonce));
    if let Some(c) = credential {
        req = req
            .header(crate::serve::VIEWER_KEY_HEADER, hex(&c.key))
            .header(crate::serve::VIEWER_SIG_HEADER, hex(&c.signature))
            .header(crate::serve::VIEWER_TS_HEADER, c.ts.to_string())
            .header(crate::serve::VIEWER_NONCE_HEADER, c.nonce_hex.clone());
    }
    let mut res = req.send().await.map_err(|e| format!("{url}: {e}"))?;
    if res.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !res.status().is_success() {
        return Err(format!("{url}: answered {}", res.status()));
    }
    let header = res
        .headers()
        .get(crate::attest::ATTEST_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let prior: Vec<(u64, Key, [u8; 64])> = res
        .headers()
        .get(crate::attest::PRIOR_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(',').take(crate::attest::MAX_PRIOR).filter_map(parse_attest).collect())
        .unwrap_or_default();
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|e| format!("{url}: {e}"))? {
        if body.len() + chunk.len() > MAX_ANSWER_BYTES {
            return Err(format!("{url}: the answer is above {MAX_ANSWER_BYTES} bytes"));
        }
        body.extend_from_slice(&chunk);
    }
    let Some(header) = header else {
        return Err(format!("{url}: answered without an attestation (not a validator's node, or it holds no key)"));
    };
    let Some((height, key, signature)) = parse_attest(&header) else {
        return Err(format!("{url}: a malformed {} header", crate::attest::ATTEST_HEADER));
    };
    let mut answers = vec![Answer { height, key, signature, body: body.clone() }];
    answers.extend(prior.into_iter().map(|(height, key, signature)| Answer {
        height,
        key,
        signature,
        body: body.clone(),
    }));
    Ok(Some(answers))
}

/// Ask every URL at once with one nonce, and one credential where the read is
/// signed.
pub(super) async fn ask(
    client: &reqwest::Client,
    urls: &[String],
    path: &str,
    nonce: [u8; 16],
    credential: Option<ReadCredential>,
) -> Asked {
    let mut tasks = tokio::task::JoinSet::new();
    for url in urls {
        let (client, url, path, credential) = (client.clone(), url.clone(), path.to_string(), credential.clone());
        tasks.spawn(async move { read_one(&client, &url, &path, &nonce, credential.as_ref()).await });
    }
    let (mut answers, mut faults, mut absent) = (Vec::new(), Vec::new(), 0usize);
    while let Some(done) = tasks.join_next().await {
        match done {
            Ok(Ok(Some(heard))) => answers.extend(heard),
            Ok(Ok(None)) => absent += 1,
            Ok(Err(fault)) => faults.push(fault),
            Err(e) => faults.push(format!("a read task failed: {e}")),
        }
    }
    if answers.is_empty() && absent > 0 {
        return Asked::Absent { faults };
    }
    Asked::Heard { answers, faults }
}

pub(crate) fn fresh_nonce() -> [u8; 16] {
    let mut nonce = [0u8; 16];
    if getrandom::getrandom(&mut nonce).is_err() {
        // The OS RNG is not there: a time-and-address nonce is still fresh per
        // request, which is all the replay defence asks of it.
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        nonce.copy_from_slice(&t.to_le_bytes());
    }
    nonce
}
