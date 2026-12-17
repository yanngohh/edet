//! The attested heads: the heads peers attest for a consensus log moved aside, counted
//! against the power that holds the height.

use std::collections::BTreeSet;
use std::time::Duration;

use malachitebft_core_types::ValidatorSet as _;

use super::sync::next_validator_set;
use super::undecided::{ledger_read_only, refuse_another_stamp};

// ---------------------------------------------------------------------------
// A consensus log moved aside: log-aside
// ---------------------------------------------------------------------------

/// The most bytes one peer's `/head` answer is read to.
const MAX_HEAD_BYTES: usize = 64 * 1024;

/// One peer's answer to `GET /head`, as `log-aside` heard it: the nonce the
/// read sent, the attestation header and the body.
pub(crate) struct HeadAnswer {
    pub url: String,
    pub nonce: [u8; 16],
    pub attest: Option<String>,
    pub body: Vec<u8>,
}

/// What the peers' attested heads say of one height (`tally_heads`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadTally {
    /// The power of the validators counted, and the set's.
    pub counted: u64,
    pub total: u64,
    /// One line an answer: counted, or why not.
    pub lines: Vec<String>,
}

impl HeadTally {
    /// More than a third of the power: an honest validator among them has
    /// committed the height.
    pub fn carries(&self) -> bool {
        3 * u128::from(self.counted) > u128::from(self.total)
    }
}

/// **The power of the validators whose answers attest a head at or past
/// `height`** (`HeadTally::carries` asks whether it is more than a third),
/// read off each answer's attestation (`x-edet-attest`, `<height>.<key>.
/// <signature>`, over `attest_digest` of this chain, the height, `GET /head`,
/// the nonce this read sent and the body): a validator's word for its head, as
/// a wallet takes it. Each key counts once, and only a key of `set` (`(key,
/// address, power)`, the set this node's ledger names for `height`) that is
/// not one of `own`, this node's own keys. A validator that rotated its key
/// after `height` signs with a key `set` does not hold and is not counted: the
/// tally fails closed, and its line says so.
pub(crate) fn tally_heads(
    chain_id: &str,
    height: u64,
    set: &[(edet_state::types::Key, u64, u64)],
    own: &[edet_state::types::Key],
    answers: &[Result<HeadAnswer, String>],
) -> HeadTally {
    use ed25519_dalek::{Signature, VerifyingKey};
    let total = set.iter().map(|&(_, _, power)| power).sum();
    let (mut counted, mut seen, mut lines) = (0u64, BTreeSet::new(), Vec::new());
    for answer in answers {
        let a = match answer {
            Ok(a) => a,
            Err(fault) => {
                lines.push(format!("{fault}: not counted"));
                continue;
            }
        };
        let url = &a.url;
        let Some(header) = &a.attest else {
            lines.push(format!(
                "{url}: answered without an attestation (not a validator's node, or it holds no key): not counted"
            ));
            continue;
        };
        let Some((at, key, signature)) = crate::corridor::parse_attest(header) else {
            lines.push(format!("{url}: a malformed {} header: not counted", crate::attest::ATTEST_HEADER));
            continue;
        };
        let digest = crate::attest::attest_digest(chain_id, at, "GET", "/head", &a.nonce, &a.body);
        let holds = VerifyingKey::from_bytes(&key)
            .and_then(|vk| vk.verify_strict(&digest, &Signature::from_bytes(&signature)))
            .is_ok();
        if !holds {
            lines.push(format!("{url}: its attestation does not verify for the nonce this read sent: not counted"));
            continue;
        }
        let Some(&(_, address, power)) = set.iter().find(|(k, _, _)| *k == key) else {
            lines.push(format!(
                "{url}: signed by key {}, which the set this ledger names for height {height} does not hold (a \
                 validator whose key rotated after {height}, or none of this set): not counted",
                crate::block::hex32(&key)
            ));
            continue;
        };
        if own.contains(&key) {
            lines.push(format!("{url}: signed by this node's own key: not counted"));
            continue;
        }
        if at < height {
            lines.push(format!("{url}: validator {address} attests height {at}, below {height}: not counted"));
            continue;
        }
        if !seen.insert(key) {
            lines.push(format!("{url}: validator {address} again: counted once"));
            continue;
        }
        counted += power;
        lines.push(format!("{url}: validator {address}, power {power}, attests height {at}"));
    }
    HeadTally { counted, total, lines }
}

/// One peer's `/head`, asked with a fresh nonce, bounded in time (the
/// client's) and in bytes.
async fn read_head(client: &reqwest::Client, url: &str) -> Result<HeadAnswer, String> {
    let nonce = crate::corridor::fresh_nonce();
    let hex: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
    let mut res = client
        .get(format!("{}/head", url.trim_end_matches('/')))
        .header(crate::attest::NONCE_HEADER, hex)
        .send()
        .await
        .map_err(|e| format!("{url}: {e}"))?;
    if !res.status().is_success() {
        return Err(format!("{url}: answered {}", res.status()));
    }
    let attest = res
        .headers()
        .get(crate::attest::ATTEST_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|e| format!("{url}: {e}"))? {
        if body.len() + chunk.len() > MAX_HEAD_BYTES {
            return Err(format!("{url}: the answer is above {MAX_HEAD_BYTES} bytes"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(HeadAnswer { url: url.to_string(), nonce, attest, body })
}

/// What `log-aside` did (`log_aside`).
pub struct LogAside {
    /// The height the log was for: the home's tip plus one.
    pub height: u64,
    pub tally: HeadTally,
    /// Where the log is now.
    pub moved_to: std::path::PathBuf,
}

/// **Move a stopped validator's consensus log aside once validators holding
/// more than a third of the power attest a head past the height it was
/// deciding** (`tally_heads`): an honest validator has committed that height,
/// so a vote this node signs at it again reaches peers that moved on, and the
/// node takes the height by sync (doc/runbook.md, section 4).
///
/// The kill stays the operator's: a home a running node holds is refused, and
/// the store's lock is held from there through the move, so no node starts on
/// the home meanwhile. The height is read off the home's ledger read-only (its
/// tip plus one), and so is the set that names whom to count. The log is
/// renamed to `wal/consensus.wal.at-H`, never over a file of that name and
/// never deleted, and the directory synced.
pub fn log_aside(home_dir: &std::path::Path, peers: &[String]) -> eyre::Result<LogAside> {
    let store_dir = home_dir.join("edet-store");
    crate::store::refuse_if_held(&store_dir)?;
    let _lock = crate::store::hold_lock(&store_dir)?;
    refuse_another_stamp(home_dir, "move its log aside")?;
    let (_, replica) = ledger_read_only(home_dir)?;
    let height = replica.height + 1;
    let wal = home_dir.join("wal");
    let (live, aside) = (wal.join("consensus.wal"), wal.join(format!("consensus.wal.at-{height}")));
    if !live.is_file() {
        eyre::bail!("{} holds no consensus log to move aside", live.display());
    }
    if aside.symlink_metadata().is_ok() {
        eyre::bail!(
            "{} exists already: a log moved aside is never overwritten or deleted, so move that one away first",
            aside.display()
        );
    }
    if peers.is_empty() {
        eyre::bail!("name the peers to ask: --peer URL[,URL...]");
    }
    let validators = next_validator_set(&replica)
        .ok_or_else(|| eyre::eyre!("the set this ledger names for height {height} will not build"))?;
    let set: Vec<(edet_state::types::Key, u64, u64)> = (0..validators.count())
        .filter_map(|i| validators.get_by_index(i))
        .map(|v| (v.public_key.to_bytes(), v.address.0, v.power))
        .collect();
    let own: Vec<edet_state::types::Key> = crate::engine_node::EdetApp::at(home_dir.to_path_buf(), None)
        .held_keys()?
        .iter()
        .map(|k| k.verifying_key().to_bytes())
        .collect();
    let answers = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let client = match reqwest::Client::builder().timeout(Duration::from_secs(10)).build() {
                Ok(client) => client,
                Err(e) => return peers.iter().map(|url| Err(format!("{url}: {e}"))).collect(),
            };
            let mut answers = Vec::new();
            for url in peers {
                answers.push(read_head(&client, url).await);
            }
            answers
        });
    let tally = tally_heads(&replica.state.chain_id, height, &set, &own, &answers);
    if !tally.carries() {
        eyre::bail!(
            "refused: validators holding {} of {} power attest a head at or past height {height}, and the log is \
             moved aside only past a third, once an honest validator has committed the height; while the set is at \
             {height}, bring another validator back instead. {}",
            tally.counted,
            tally.total,
            tally.lines.join("; ")
        );
    }
    std::fs::rename(&live, &aside)?;
    crate::store::sync_dir(&wal)?;
    Ok(LogAside { height, tally, moved_to: aside })
}
