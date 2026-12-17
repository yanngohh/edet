//! Judging what a partner served: its pages of sends and mirrors, a row, its
//! unit, set and rate, each against the attestations that vouch for it.

use std::collections::BTreeMap;

use serde::Deserialize;

use edet_kernel::constants as k;
use edet_state::attest::attest_digest;
use edet_state::corridor::{
    path_safe, MirrorsPage, Quorum, SendRow, SendsPage, UnitBody, WireSendStatus, MAX_CHAIN_ID_LEN,
};
use edet_state::types::Key;

use crate::block::{hex32, unhex32};

use super::read::{refusal, Answer, Refusal};
use super::route::RouteAnswer;
use super::{PartnerRate, RUN_GAP};

// ----------------------------------------------------------- the judgements --

/// **A page of the partner's line toward us, read back** (`corridor::SendsPage`,
/// the struct the state parses): served by `partner` for `ours` from `from`,
/// or why it does not read.
pub fn judge_page(body: &[u8], partner: &str, ours: &str, from: u64) -> Result<SendsPage, String> {
    let page: SendsPage = serde_json::from_slice(body).map_err(|e| format!("the page does not read: {e}"))?;
    if page.chain_id != partner || page.partner != ours || page.from != from {
        return Err(format!(
            "the page names chain {:?}, corridor {:?}, from {}; asked for {partner:?}, {ours:?}, {from}",
            page.chain_id, page.partner, page.from
        ));
    }
    same_stamp(page.protocol)?;
    Ok(page)
}

/// **A page served at another protocol stamp is not read**: the ledger
/// refuses it as evidence (`ET-COR-005`), since a ledger of another stamp may
/// read a send's terms otherwise, so the service says so once rather than
/// building an envelope the ledger refuses.
fn same_stamp(protocol: u32) -> Result<(), String> {
    let ours = edet_state::codec::PROTOCOL_VERSION;
    if protocol != ours {
        return Err(format!(
            "the partner serves protocol stamp {protocol} and this ledger speaks {ours}: its pages are not read \
             until both run one stamp"
        ));
    }
    Ok(())
}

/// **A page of the partner's record of our line, read back**
/// (`corridor::MirrorsPage`, the struct the state parses): served by
/// `partner` for `ours` from `from`, or why it does not read. What the settle
/// duty reads, and the evidence a settlement carries.
pub fn judge_mirrors_page(body: &[u8], partner: &str, ours: &str, from: u64) -> Result<MirrorsPage, String> {
    let page: MirrorsPage =
        serde_json::from_slice(body).map_err(|e| format!("the page of mirrors does not read: {e}"))?;
    if page.chain_id != partner || page.partner != ours || page.from != from {
        return Err(format!(
            "the page of mirrors names chain {:?}, corridor {:?}, from {}; asked for {partner:?}, {ours:?}, {from}",
            page.chain_id, page.partner, page.from
        ));
    }
    same_stamp(page.protocol)?;
    Ok(page)
}

#[derive(Deserialize)]
struct SetRead {
    chain_id: String,
    validators: Vec<ValidatorRead>,
}

#[derive(Deserialize)]
struct ValidatorRead {
    consensus_key: String,
    power: u64,
}

/// What the service does about one of the partner's sends, once it is
/// attested.
#[derive(Debug, PartialEq, Eq)]
pub enum SendJudgement {
    /// Ask the beneficiary to sign the mirror.
    Mirror { beneficiary: Key, amount_minor: u64, day: u64 },
    /// Carry the send on toward the first chain of its route
    /// (`Tx::CorridorForward`): it is routed past this ledger, and never a
    /// mirror's.
    Forward { beneficiary: Key, amount_minor: u64, day: u64, route: Vec<String> },
    /// The wait is over, or the partner gave the send up (`lost`): record
    /// the refusal.
    Refuse,
    /// Neither can apply, and the ledger would refuse either, named.
    Stuck(String),
}

/// **Mirror, forward or refuse the partner's send on `row`?** `today` is
/// this ledger's calendar day (`State::calendar_epoch`), the one clock two
/// ledgers share, and `entered` the day the row's number entered the window
/// (`corridor::entered_day`): the wait counts from the later of it and the
/// send's own day. **A send the partner reports `lost` is refused at once**:
/// its sender's ledger has given it up (`corridor::sweep_lost`, a close) and
/// the ledger here refuses it without the wait, so it does not hold its
/// place; its other fields are not read (a number no longer in flight there
/// serves them empty). **A send with a route is a forward's**, inside its
/// wait, and never offered as a mirror. Whether the mirror or the forward can
/// apply at all is the caller's to ask of the ledger (`corridor::refusal_due`,
/// `cannot_mirror`, `cannot_forward`).
pub fn judge_row(row: &SendRow, today: u64, entered: u64) -> Result<SendJudgement, String> {
    match row.status {
        WireSendStatus::Sent => {}
        WireSendStatus::Lost => return Ok(SendJudgement::Refuse),
        other => {
            return Ok(SendJudgement::Stuck(format!(
                "the partner reports send {} as {}, and the ledger mirrors, forwards or refuses only a send that \
                 is sent, or refuses one that is lost",
                row.n,
                serde_json::to_string(&other).unwrap_or_default()
            )))
        }
    }
    let Some(beneficiary) = unhex32(&row.beneficiary) else {
        return Err(format!("send {}: the beneficiary is not 64 hex characters", row.n));
    };
    if today >= row.day.max(entered).saturating_add(k::CORRIDOR_WAIT_DAYS) {
        return Ok(SendJudgement::Refuse);
    }
    if !row.route.is_empty() {
        return Ok(SendJudgement::Forward {
            beneficiary,
            amount_minor: row.amount_minor,
            day: row.day,
            route: row.route.clone(),
        });
    }
    Ok(SendJudgement::Mirror { beneficiary, amount_minor: row.amount_minor, day: row.day })
}

/// **The unhandled numbers of the line as runs to read**, `(first, length)`:
/// consecutive numbers, and numbers parted by fewer than `RUN_GAP` handled
/// ones, are one run, read as one page from its first number. The settle
/// duty reads our sends in flight the same way.
pub fn runs_of(unhandled: &[u64]) -> Vec<(u64, u64)> {
    let mut runs: Vec<(u64, u64)> = Vec::new();
    for &n in unhandled {
        match runs.last_mut() {
            Some((from, len)) if n - (*from + *len) < RUN_GAP => *len = n - *from + 1,
            _ => runs.push((n, 1)),
        }
    }
    runs
}

/// `runs_of`, each run cut into pieces of at most `k::CORRIDOR_WINDOW`
/// numbers, the most one page may ask.
pub(super) fn pages_of(numbers: &[u64]) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    for (from, len) in runs_of(numbers) {
        let mut at = from;
        while at < from + len {
            let take = (from + len - at).min(k::CORRIDOR_WINDOW);
            out.push((at, take));
            at += take;
        }
    }
    out
}

/// Whether a page from `from` (at most `k::CORRIDOR_WINDOW` wide) could name
/// any of the `sorted` numbers.
pub(super) fn any_on_page(sorted: &[u64], from: u64) -> bool {
    let at = sorted.partition_point(|&n| n < from);
    sorted.get(at).is_some_and(|&n| n - from < k::CORRIDOR_WINDOW)
}

/// The unit a partner served (`corridor::UnitBody`, the struct the state parses
/// too): its `v_base` in its own minor units, or why it does not read.
pub fn served_unit(body: &[u8], partner: &str) -> Result<u64, String> {
    let unit: UnitBody = serde_json::from_slice(body).map_err(|e| format!("the unit's body does not read: {e}"))?;
    if unit.chain_id != partner {
        return Err(format!("the unit names chain {:?}, asked for {partner:?}", unit.chain_id));
    }
    if unit.v_base_minor == 0 {
        return Err("the partner serves a unit of nothing".to_string());
    }
    Ok(unit.v_base_minor)
}

/// The set a partner served, with the power-less left out as the registry
/// leaves them and sorted by key as the ledger records one (so the vouching
/// the service asks before it submits is counted as the ledger counts it), or
/// why it does not read.
pub fn served_set(body: &[u8], partner: &str) -> Result<Vec<(Key, u64)>, String> {
    let read: SetRead = serde_json::from_slice(body).map_err(|e| format!("the set's body does not read: {e}"))?;
    if read.chain_id != partner {
        return Err(format!("the set names chain {:?}, asked for {partner:?}", read.chain_id));
    }
    let mut set = Vec::with_capacity(read.validators.len());
    for v in read.validators {
        let key = unhex32(&v.consensus_key).ok_or("a consensus key is not 64 hex characters")?;
        if v.power > 0 {
            set.push((key, v.power));
        }
    }
    set.sort_by_key(|&(key, _)| key);
    Ok(set)
}

/// One row of a partner's `/corridors`, `/corridors/<chain>` (its corridor to
/// `chain`), as far as the service reads it: the ledger's status, rate and
/// forwarding dial, and the partner's node's word on the other side's rate.
#[derive(Deserialize)]
struct CorridorRow {
    partner: String,
    status: String,
    rate_ppb: u64,
    #[serde(default)]
    forwarding: bool,
    #[serde(default)]
    partner_rate_ppb: Option<u64>,
}

/// A partner's row for its corridor to `chain`, or why it does not read.
fn corridor_row_of(body: &[u8], chain: &str) -> Result<CorridorRow, String> {
    let row: CorridorRow =
        serde_json::from_slice(body).map_err(|e| format!("the corridor's row does not read: {e}"))?;
    if row.partner != chain {
        return Err(format!("the row names corridor {:?}, asked for {chain:?}", row.partner));
    }
    Ok(row)
}

/// **The rate and the forwarding dial a partner's row states for its
/// corridor to `ours`** (`/corridors/<ours>`), `None` where that corridor is
/// not open, or why the body does not read.
pub fn served_rate(body: &[u8], ours: &str) -> Result<Option<(u64, bool)>, String> {
    let row = corridor_row_of(body, ours)?;
    Ok((row.status == "open").then_some((row.rate_ppb, row.forwarding)))
}

/// **What more than a third of a recorded set attested a body to say**:
/// `reading`, the smallest partner height among the attestations that said
/// it, and each of those validators' power with its own word beside it.
struct Attested<K, V> {
    reading: K,
    height: u64,
    words: Vec<(u128, V)>,
}

/// **The answers held to the recorded set and read, and grouped by what they
/// say, not by their bytes.**
///
/// Each answer is held to what `assemble` holds it to (a key of the recorded
/// set, a signature over its own body at its own height) and read by `read`
/// into the ledger's word `K`, which the answers are grouped by, and the
/// node's own word `V`, which they are not: the body is a row that carries
/// the partner node's own figures beside the ledger's (its
/// `partner_rate_ppb`, its `partner_forwarding`), so two honest nodes may
/// serve different bytes that say one thing. A key heard twice keeps its
/// highest height. The reading carried by the most power is taken if it
/// clears a third, with the smallest height among its attestations. Nothing
/// here is evidence a transaction carries: the figure is the node's to serve.
fn attested_reading<K: Ord + Clone, V>(
    partner: &str,
    set: &[(Key, u64)],
    path: &str,
    nonce: &[u8; 16],
    answers: Vec<Answer>,
    read: impl Fn(&[u8]) -> Result<(K, V), String>,
) -> Result<Attested<K, V>, Refusal> {
    use ed25519_dalek::{Signature, VerifyingKey};
    let total: u128 = set.iter().map(|&(_, p)| p as u128).sum();
    let mut set_aside: Vec<String> = Vec::new();
    // key -> (height, what its body says)
    let mut heard: BTreeMap<Key, (u64, K, V)> = BTreeMap::new();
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
        let (reading, word) = match read(&a.body) {
            Ok(said) => said,
            Err(why) => {
                set_aside.push(format!("{}: {why}", hex32(&a.key)));
                continue;
            }
        };
        if heard.get(&a.key).is_none_or(|&(height, _, _)| height < a.height) {
            heard.insert(a.key, (a.height, reading, word));
        }
    }
    let weight = |key: &Key| set.iter().find(|(k, _)| k == key).map_or(0, |&(_, p)| p as u128);
    // reading -> (power, smallest height)
    let mut groups: BTreeMap<K, (u128, u64)> = BTreeMap::new();
    for (key, (height, reading, _)) in &heard {
        let g = groups.entry(reading.clone()).or_insert((0, u64::MAX));
        g.0 += weight(key);
        g.1 = g.1.min(*height);
    }
    let Some((reading, (power, height))) = groups.into_iter().max_by_key(|&(_, (power, _))| power) else {
        let why =
            if set_aside.is_empty() { "no validator attested the answer".to_string() } else { set_aside.join("; ") };
        return Err(refusal(why));
    };
    if !Quorum::Third.clears(power, total) {
        let mut reason =
            format!("{power} of {total} recorded power attested one answer, and this needs more than a third");
        if !set_aside.is_empty() {
            reason.push_str(&format!(" (set aside: {})", set_aside.join("; ")));
        }
        return Err(refusal(reason));
    }
    let words = heard
        .into_iter()
        .filter(|(_, (_, r, _))| *r == reading)
        .map(|(key, (_, _, word))| (weight(&key), word))
        .collect();
    Ok(Attested { reading, height, words })
}

/// **The partner's side of its corridor to us, as more than a third of the
/// recorded set attested it**: the rate its ledger pays and its forwarding
/// dial, read off its row (`/corridors/<ours>`) and grouped by those two and
/// not by the bytes (`attested_reading`), or why not. `Ok(None)` is a third
/// that agreed the partner's corridor to us is not open.
pub fn attested_rate(
    partner: &str,
    set: &[(Key, u64)],
    path: &str,
    nonce: &[u8; 16],
    ours: &str,
    answers: Vec<Answer>,
) -> Result<Option<PartnerRate>, Refusal> {
    let seen = attested_reading(partner, set, path, nonce, answers, |body| served_rate(body, ours).map(|r| (r, ())))?;
    Ok(seen
        .reading
        .map(|(rate_ppb, forwarding)| PartnerRate { rate_ppb, forwarding, height: seen.height }))
}

/// **Whether a partner forwards onward to `to`, as more than a third of the
/// set this ledger records for it attested its row for that corridor**
/// (`/corridors/<to>`): `Some` where the corridor is open and its forwarding
/// dial on, carrying the partner's node's word on `to`'s rate toward the
/// partner (that row's `partner_rate_ppb`), the one carried by the most
/// power; `None` where it is not, or why the answers clear nothing.
pub fn attested_onward(
    partner: &str,
    set: &[(Key, u64)],
    path: &str,
    nonce: &[u8; 16],
    to: &str,
    answers: Vec<Answer>,
) -> Result<Option<Option<u64>>, Refusal> {
    let seen = attested_reading(partner, set, path, nonce, answers, |body| {
        let row = corridor_row_of(body, to)?;
        Ok((row.status == "open" && row.forwarding, row.partner_rate_ppb))
    })?;
    if !seen.reading {
        return Ok(None);
    }
    let mut by_power: BTreeMap<Option<u64>, u128> = BTreeMap::new();
    for (power, word) in seen.words {
        *by_power.entry(word).or_default() += power;
    }
    Ok(Some(by_power.into_iter().max_by_key(|&(_, power)| power).and_then(|(word, _)| word)))
}

/// **A partner's partner that forwards to the destination**, as a partner's
/// node says in its own route search (`attested_deep`): `next`'s rate for its
/// corridor to the partner and the destination's rate for its corridor to
/// `next`, each the partner's node's word or `None`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeepHop {
    pub next: String,
    pub next_rate_ppb: Option<u64>,
    pub onward_rate_ppb: Option<u64>,
}

/// **Whom a partner's own route search to `to` names, as more than a third of
/// the set this ledger records for the partner attested it**
/// (`/corridor/route?to=<to>` at the partner's node): the chains of its `via`
/// that a path can carry, other than this chain (`ours`), `to` and the
/// partner, are the reading the answers are grouped by (sorted, the list may
/// be empty), so two validators whose nodes quote different rates for the same
/// chains still count as one. The rates are the node's word, the ones carried
/// by the most power; an entry that is itself two deep is not read. Why not,
/// where the answers clear nothing.
pub fn attested_deep(
    partner: &str,
    set: &[(Key, u64)],
    path: &str,
    nonce: &[u8; 16],
    ours: &str,
    to: &str,
    answers: Vec<Answer>,
) -> Result<Vec<DeepHop>, Refusal> {
    type Rates = Vec<(Option<u64>, Option<u64>)>;
    let seen = attested_reading(partner, set, path, nonce, answers, |body| {
        let answer: RouteAnswer =
            serde_json::from_slice(body).map_err(|e| format!("the partner's route does not read: {e}"))?;
        if answer.to != to {
            return Err(format!("the route names {:?}, asked for {to:?}", answer.to));
        }
        let mut named: BTreeMap<String, (Option<u64>, Option<u64>)> = BTreeMap::new();
        for v in answer.via.into_iter().filter(|v| v.next.is_none()) {
            let fit = path_safe(&v.partner)
                && v.partner.len() <= MAX_CHAIN_ID_LEN
                && v.partner != ours
                && v.partner != to
                && v.partner != partner;
            if fit {
                named.entry(v.partner).or_insert((v.partner_rate_ppb, v.onward_rate_ppb));
            }
        }
        let (ids, rates): (Vec<String>, Rates) = named.into_iter().unzip();
        Ok((ids, rates))
    })?;
    let mut by_power: BTreeMap<Rates, u128> = BTreeMap::new();
    for (power, word) in seen.words {
        *by_power.entry(word).or_default() += power;
    }
    let rates = by_power
        .into_iter()
        .max_by_key(|&(_, power)| power)
        .map(|(word, _)| word)
        .unwrap_or_default();
    Ok(seen
        .reading
        .into_iter()
        .zip(rates)
        .map(|(next, (next_rate_ppb, onward_rate_ppb))| DeepHop { next, next_rate_ppb, onward_rate_ppb })
        .collect())
}
