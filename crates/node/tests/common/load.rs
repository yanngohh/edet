//! **A steady load of valid signed transactions** against a federation's
//! client ports, for a harness that must keep a chain busy for as long as it
//! runs: a crash harness that wants blocks with something in them and a soak
//! that wants a day of them.
//!
//! What it submits cannot run the ledger out of anything. Each round is two
//! purchases between two dev members, `a` buying from `b` and then `b`
//! buying from `a` for the same amount: the first books a covered debt on `a`
//! (the dev seed covers it) and leaves `b` a balance, and the second spends
//! that balance to pay the debt down, which books nothing and is free
//! (`bond::bond_multiple`). Both are back to nothing after a round, so the
//! debts never accumulate, and a bond is reserved only for the first and only
//! for an epoch.
//!
//! Every transaction is signed here with the dev keys (`block::dev_secret`),
//! stamped with a window read from the chain (`/network`'s epoch), and posted
//! to the client ports in turn, skipping a port that does not answer (a node
//! the harness has killed). Its outcome is read back from any live port a few
//! seconds later and tallied (`LoadStats`), so a harness can say how many
//! committed and, of those that did not, why.
//!
//! Beside it, `Readers`: members reading as a wallet on screen reads, signed
//! and answered sealed, tallied the same way (`ReadStats`).

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use edet_node::block::{counter_nonce, dev_secret, hex32, sign_tx};
use edet_state::tx::Tx;
use edet_state::types::Party;

/// What the load has done, readable while it runs.
#[derive(Default)]
pub struct LoadStats {
    /// Transactions signed and offered to a port.
    pub submitted: AtomicU64,
    /// The ones a node queued.
    pub queued: AtomicU64,
    /// The ones every port that answered refused, or that no port answered.
    pub not_queued: AtomicU64,
    /// Outcomes read back: committed, rejected at commit, never seen.
    pub ok: AtomicU64,
    pub rejected: AtomicU64,
    pub lost: AtomicU64,
    /// Refusals at the ingress (`refused` codes) and rejections at commit
    /// (`code`s), by code.
    pub codes: Mutex<BTreeMap<String, u64>>,
}

impl LoadStats {
    fn code(&self, kind: &str, code: &str) {
        *self
            .codes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(format!("{kind}:{code}"))
            .or_default() += 1;
    }

    /// `(submitted, queued, ok, rejected, lost)`.
    pub fn counts(&self) -> (u64, u64, u64, u64, u64) {
        let get = |a: &AtomicU64| a.load(Ordering::Relaxed);
        (get(&self.submitted), get(&self.queued), get(&self.ok), get(&self.rejected), get(&self.lost))
    }

    /// The codes tallied so far, as one line.
    pub fn codes_line(&self) -> String {
        let codes = self.codes.lock().unwrap_or_else(|e| e.into_inner());
        if codes.is_empty() {
            return "none".to_string();
        }
        codes
            .iter()
            .map(|(code, n)| format!("{code} x{n}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// A load running on a thread of its own until dropped.
pub struct Load {
    stop: Arc<AtomicBool>,
    pub stats: Arc<LoadStats>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// How long an outcome is awaited before the transaction counts as lost: a
/// block a second on an idle chain, and a node that was killed and restarted
/// in between is a handful of seconds more.
const LOST_AFTER: Duration = Duration::from_secs(120);
/// How long after its submission an outcome is first asked for.
const ASK_AFTER: Duration = Duration::from_secs(4);

impl Load {
    /// Start submitting one transaction every `every`, round after round
    /// through `pairs` of dev members (each round alternates which of its two
    /// buys first, from one pass of `pairs` to the next), at the client
    /// `ports`. `nonce_from` is the first nonce counter, so that two loads on
    /// one chain never repeat an id.
    ///
    /// **The pairs decide who is billed.** The first purchase of a round is
    /// bonded on the lower member id of its two (the first signer in canonical
    /// order who can pay), so a load that must run for hours spreads its bonds
    /// over its bearers, `neighbours` rather than `every_pair`, and keeps to a
    /// pace their headroom carries until the epoch turns (`malachite_soak`'s
    /// `BondBudget`): a bond holds until then, and an epoch is a day.
    pub fn start(ports: Vec<u16>, pairs: Vec<(u8, u8)>, every: Duration, nonce_from: u64) -> Load {
        let stop = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(LoadStats::default());
        let thread = {
            let (stop, stats) = (stop.clone(), stats.clone());
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("a runtime for the load");
                rt.block_on(drive(ports, pairs, every, nonce_from, stop, stats));
            })
        };
        Load { stop, stats, thread: Some(thread) }
    }
}

impl Drop for Load {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn url(port: u16, path: &str) -> String {
    format!("http://127.0.0.1:{port}{path}")
}

/// The chain's epoch as the first port that answers reports it.
async fn epoch_of(client: &reqwest::Client, ports: &[u16]) -> Option<u64> {
    for &port in ports {
        let Ok(response) = client.get(url(port, "/network")).send().await else { continue };
        let Ok(v) = response.json::<serde_json::Value>().await else { continue };
        if let Some(epoch) = v["epoch"].as_u64() {
            return Some(epoch);
        }
    }
    None
}

/// Offer `tx` to the ports in turn, starting at `first`; the hash, and
/// whether a node queued it.
async fn offer(
    client: &reqwest::Client,
    ports: &[u16],
    first: usize,
    tx: &edet_node::block::SignedTx,
    stats: &LoadStats,
) -> (String, bool) {
    let hash = hex32(&tx.hash().expect("a transaction hash"));
    stats.submitted.fetch_add(1, Ordering::Relaxed);
    for k in 0..ports.len() {
        let port = ports[(first + k) % ports.len()];
        let Ok(response) = client.post(url(port, "/tx")).json(tx).send().await else { continue };
        let Ok(v) = response.json::<serde_json::Value>().await else { continue };
        if v["queued"].as_bool() == Some(true) {
            stats.queued.fetch_add(1, Ordering::Relaxed);
            return (hash, true);
        }
        stats.code("refused", v["refused"].as_str().unwrap_or("?"));
        // A refusal on the ledger's account (a bond, a window) is the same at
        // every node; one on this node's (a bucket, a duplicate) may not be.
    }
    stats.not_queued.fetch_add(1, Ordering::Relaxed);
    (hash, false)
}

/// Read the outcome of `hash` from the first port that has one.
async fn outcome_of(client: &reqwest::Client, ports: &[u16], hash: &str) -> Option<serde_json::Value> {
    // As founder 0, a validator of the dev chain: an outcome is told to the
    // ones who signed it and to validators (`views::tx_outcome`).
    for &port in ports {
        let v = super::outcome_as(client, port, edet_node::block::DEV_CHAIN_ID, 0, &dev_secret(0), hash).await;
        if matches!(v["status"].as_str(), Some("ok") | Some("rejected")) {
            return Some(v);
        }
    }
    None
}

/// Every ordered pair of the first `members` dev members.
pub fn every_pair(members: u8) -> Vec<(u8, u8)> {
    (0..members)
        .flat_map(|a| (0..members).filter(move |&b| b != a).map(move |b| (a, b)))
        .collect()
}

/// The pairs of neighbours `(0, 1)`, `(1, 2)` … among the first `members`:
/// each of the lower `members - 1` bears the bond of one pair, in turn.
pub fn neighbours(members: u8) -> Vec<(u8, u8)> {
    (0..members.saturating_sub(1)).map(|a| (a, a + 1)).collect()
}

async fn drive(
    ports: Vec<u16>,
    pairs: Vec<(u8, u8)>,
    every: Duration,
    nonce_from: u64,
    stop: Arc<AtomicBool>,
    stats: Arc<LoadStats>,
) {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .expect("an HTTP client");
    let (mut epoch, mut epoch_read) = (0u64, None::<Instant>);
    let mut waiting: VecDeque<(Instant, String)> = VecDeque::new();
    let mut counter = nonce_from;
    let mut round = 0u64;
    let mut pending_second: Option<Tx> = None;
    let mut second_signers: Vec<[u8; 32]> = Vec::new();
    while !stop.load(Ordering::SeqCst) {
        if epoch_read.is_none_or(|at| at.elapsed() > Duration::from_secs(20)) {
            match epoch_of(&client, &ports).await {
                Some(e) => (epoch, epoch_read) = (e, Some(Instant::now())),
                None => {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    continue;
                }
            }
        }
        // The next transaction of the schedule: the first purchase of a round
        // and then, one turn later, its mirror.
        let (tx, signers) = match pending_second.take() {
            Some(tx) => (tx, std::mem::take(&mut second_signers)),
            None => {
                let len = pairs.len() as u64;
                let (x, y) = pairs[(round % len) as usize];
                let (a, b) = if (round / len).is_multiple_of(2) {
                    (u64::from(x), u64::from(y))
                } else {
                    (u64::from(y), u64::from(x))
                };
                let amount = 10.0 + (round % 5) as f64 * 5.0;
                round += 1;
                let sale = |buyer: u64, seller: u64| Tx::Sale {
                    seller: Party::Member(seller),
                    buyer: Party::Member(buyer),
                    amount,
                    maturity_epochs: 30,
                    arb: None,
                };
                pending_second = Some(sale(b, a));
                second_signers = vec![dev_secret(b as u8), dev_secret(a as u8)];
                (sale(a, b), vec![dev_secret(a as u8), dev_secret(b as u8)])
            }
        };
        counter += 1;
        let signed = sign_tx(
            edet_node::block::DEV_CHAIN_ID,
            tx,
            counter_nonce(counter),
            epoch + edet_kernel::constants::MAX_TX_LIFETIME_EPOCHS,
            &signers,
        )
        .expect("a signed transaction");
        let (hash, queued) = offer(&client, &ports, counter as usize, &signed, &stats).await;
        if queued && waiting.len() < 4096 {
            waiting.push_back((Instant::now(), hash));
        }

        // Outcomes of what was submitted long enough ago to have committed.
        let mut asked = 0;
        while asked < 4 {
            let Some((at, hash)) = waiting.front().cloned() else { break };
            if at.elapsed() < ASK_AFTER {
                break;
            }
            asked += 1;
            waiting.pop_front();
            match outcome_of(&client, &ports, &hash).await {
                Some(v) if v["status"].as_str() == Some("ok") => {
                    stats.ok.fetch_add(1, Ordering::Relaxed);
                }
                Some(v) => {
                    stats.rejected.fetch_add(1, Ordering::Relaxed);
                    stats.code("rejected", v["code"].as_str().unwrap_or("?"));
                }
                None if at.elapsed() > LOST_AFTER => {
                    stats.lost.fetch_add(1, Ordering::Relaxed);
                }
                None => waiting.push_back((at, hash)),
            }
        }
        tokio::time::sleep(every).await;
    }
}

/// What the readers have read, readable while they run.
#[derive(Default)]
pub struct ReadStats {
    /// Reads answered and opened with the reader's key.
    pub opened: AtomicU64,
    /// Reads answered with a status that is not a success.
    pub refused: AtomicU64,
    /// Reads answered with bytes the reader's key does not open to JSON.
    pub unopened: AtomicU64,
    /// Reads never answered.
    pub unanswered: AtomicU64,
    /// Every read that was not opened, by what it got instead.
    pub why: Mutex<BTreeMap<String, u64>>,
}

impl ReadStats {
    fn not(&self, counter: &AtomicU64, why: String) {
        counter.fetch_add(1, Ordering::Relaxed);
        *self.why.lock().unwrap_or_else(|e| e.into_inner()).entry(why).or_default() += 1;
    }

    /// `(opened, refused, unopened, unanswered)`.
    pub fn counts(&self) -> (u64, u64, u64, u64) {
        let get = |a: &AtomicU64| a.load(Ordering::Relaxed);
        (get(&self.opened), get(&self.refused), get(&self.unopened), get(&self.unanswered))
    }

    /// What the reads that were not opened got, as one line.
    pub fn why_line(&self) -> String {
        let why = self.why.lock().unwrap_or_else(|e| e.into_inner());
        if why.is_empty() {
            return "none".to_string();
        }
        why.iter().map(|(w, n)| format!("{w} x{n}")).collect::<Vec<_>>().join(", ")
    }
}

/// **A steady load of signed reads**, beside the transactions: dev members
/// polling as a wallet on screen polls, each one read every `every`, turn by
/// turn through what a wallet reads of its own (`/pending/<id>`,
/// `/member/<id>`) and of the ledger (`/params`), each at the next client port
/// in turn, every answer sealed to the reader and opened with its key
/// (`super::read_as`). A member's reads spend its own read budget (30 a second
/// refill, `NodeCore::allow_member_read_cost`), which a wallet's pace leaves
/// far from empty: a read refused is something the node did, not the load.
pub struct Readers {
    stop: Arc<AtomicBool>,
    pub stats: Arc<ReadStats>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// How long a read is waited for before it counts as unanswered.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

impl Readers {
    /// Start `members` reading, each once every `every`, at the client `ports`.
    pub fn start(ports: Vec<u16>, members: Vec<u8>, every: Duration) -> Readers {
        let stop = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(ReadStats::default());
        let thread = {
            let (stop, stats) = (stop.clone(), stats.clone());
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("a runtime for the readers");
                rt.block_on(read(ports, members, every, stop, stats));
            })
        };
        Readers { stop, stats, thread: Some(thread) }
    }
}

impl Drop for Readers {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

async fn read(ports: Vec<u16>, members: Vec<u8>, every: Duration, stop: Arc<AtomicBool>, stats: Arc<ReadStats>) {
    let client = super::client();
    // One read every `every / members`, so each member reads once an `every`.
    let gap = every / members.len().max(1) as u32;
    let mut turn = 0usize;
    while !stop.load(Ordering::SeqCst) {
        let member = members[turn % members.len()];
        let path = match (turn / members.len()) % 3 {
            0 => format!("/pending/{member}"),
            1 => format!("/member/{member}"),
            _ => "/params".to_string(),
        };
        let port = ports[turn % ports.len()];
        turn += 1;
        let secret = dev_secret(member);
        let read = super::read_as(&client, port, edet_node::block::DEV_CHAIN_ID, u64::from(member), &secret, &path);
        match tokio::time::timeout(READ_TIMEOUT, read).await {
            Ok(Ok(_)) => {
                stats.opened.fetch_add(1, Ordering::Relaxed);
            }
            Ok(Err(super::ReadFail::Status(status))) => stats.not(&stats.refused, format!("HTTP {status}")),
            Ok(Err(super::ReadFail::Unopened(why))) => {
                stats.not(&stats.unopened, format!("{path}: {}", why.chars().take(160).collect::<String>()))
            }
            Ok(Err(super::ReadFail::Transport(why))) => stats.not(&stats.unanswered, why),
            Err(_) => stats.not(&stats.unanswered, format!("no answer in {READ_TIMEOUT:?}")),
        }
        tokio::time::sleep(gap).await;
    }
}
