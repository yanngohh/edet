//! The wire forms read from a partner chain: its send and mirror pages, its
//! validator set and unit, and the readers that parse them.

use serde::{Deserialize, Serialize};

use edet_kernel::constants as k;

use crate::errors::*;
use crate::state::State;
use crate::types::*;

use super::evidence::{key_from_hex, verify_evidence};
use super::window::path_safe;

/// A send's status as the views write it and the state reads it: the one
/// vocabulary both ledgers share (`SendStatus` is the ledger's own).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WireSendStatus {
    Sent,
    Mirrored,
    Refused,
    Refunded,
    Lost,
}

/// **`GET /corridor/<P>/sends?from=<n>&limit=<l>` as a partner serves it, and
/// as this ledger reads it**: one struct for the server and the reader (the
/// node builds it, `serve::views::corridor_sends_page_on`; `partner_page`
/// parses it). A page of the server's line toward the reader `partner`: the
/// sends numbered from `from` on, at most `limit` of them and never past
/// `next_send`, cut where the page would outgrow what a transaction carries
/// (the server's bound), so a reader finds a number missing from a page and
/// asks the next one. **A number below `next_send` whose send is no longer in
/// flight is a row too, `lost`**, the other fields zero or empty: the shape a
/// refusal reads, since the number is one the reader never handled (a send
/// settled here was handled there first). Unknown fields are ignored, so a
/// node may serve more than the state reads.
///
/// The page is the evidence a mirror, a forward and a refusal carry, whatever
/// its size under the transaction's bound: the state picks the row of the
/// number a mirror or a forward names out of it (`row_of`), and a refusal
/// acts on every row that is a number of the window not yet handled, so one
/// attested read of the partner's line stands behind every number it covers.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SendsPage {
    /// The reader: the chain the sends are to.
    pub partner: String,
    /// The server: the chain the sends are from.
    pub chain_id: String,
    /// The first number asked for.
    pub from: u64,
    /// The server's next number: the page ends there or at its bound.
    pub next_send: u64,
    pub sends: Vec<SendRow>,
    /// **The protocol the server speaks** (`codec::PROTOCOL_VERSION`), required:
    /// a reader on another stamp may read the rows another way, so a page is
    /// read only by a ledger on its own stamp (`ET-COR-005` otherwise).
    pub protocol: u32,
}

/// Where a send on a page is a hub's forward: the partner it came in from
/// and its number there, as the serving ledger's node names them. Read by a
/// wallet to say where a payment came from; never by the state.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ForwardedFrom {
    pub partner: String,
    pub n: u64,
}

/// One send on a page (`SendsPage`): what the reading ledger acts on.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SendRow {
    pub n: u64,
    /// The sender's row on the serving ledger: read by a wallet to name the
    /// payer, never by the state.
    pub sender: MemberId,
    /// The key to be paid on the route's last chain, or the reading ledger,
    /// 64 hex characters.
    pub beneficiary: String,
    /// In the server's minor units.
    pub amount_minor: u64,
    /// The calendar day of the send (`State::calendar_epoch`).
    pub day: u64,
    pub status: WireSendStatus,
    /// **The chains the payment goes on to past the reading ledger**, in
    /// order; empty for a payment to one of its members. What makes a send a
    /// forward there (`forward`).
    #[serde(default)]
    pub route: Vec<String>,
    /// Where the send is itself a hub's forward (`SendRecord.forwarded_from`).
    #[serde(default)]
    pub forwarded_from: Option<ForwardedFrom>,
}

/// **The path of a page of this chain's line toward `reader`**: what the
/// reading ledger asks, byte for byte, and what its evidence must carry.
pub fn sends_page_path(reader: &str, from: u64, limit: u64) -> String {
    format!("/corridor/{reader}/sends?from={from}&limit={limit}")
}

/// A page path read back: the reader, `from` and `limit`, for a path exactly
/// as `sends_page_path` writes one, and nothing else (`None`).
pub fn parse_sends_page_path(path: &str) -> Option<(&str, u64, u64)> {
    let rest = path.strip_prefix("/corridor/")?;
    let (reader, query) = rest.split_once("/sends?from=")?;
    let (from, limit) = query.split_once("&limit=")?;
    let (from, limit): (u64, u64) = (from.parse().ok()?, limit.parse().ok()?);
    (path_safe(reader) && path == sends_page_path(reader, from, limit)).then_some((reader, from, limit))
}

/// **The evidence's path, held to a page of THIS chain's line**: a page path
/// (`parse_sends_page_path`) naming `chain_id` as the reader, asking at most
/// `k::CORRIDOR_WINDOW` numbers and at least one; `(from, limit)`. Anything
/// else is evidence of something else (`ET-COR-004`). What a refusal reads,
/// which acts on every covered number that is due.
pub fn page_path_of(chain_id: &str, evidence: &Evidence) -> Res<(u64, u64)> {
    let refused = Error(ET_COR_EVIDENCE);
    let (reader, from, limit) = parse_sends_page_path(&evidence.path).ok_or(refused)?;
    if reader != chain_id || limit == 0 || limit > k::CORRIDOR_WINDOW {
        return Err(refused);
    }
    Ok((from, limit))
}

/// **The evidence's path, held to a page of THIS chain's line that covers
/// `n`**: `page_path_of`, from one at or below `n` to past it. The
/// transition's expected path is the evidence's own once it holds, so that a
/// node reads a page once for every number it covers.
pub fn covering_page_path<'a>(chain_id: &str, evidence: &'a Evidence, n: u64) -> Res<&'a str> {
    let (from, limit) = page_path_of(chain_id, evidence)?;
    if n < from || n - from >= limit {
        return Err(Error(ET_COR_EVIDENCE));
    }
    Ok(&evidence.path)
}

/// How a ledger handled one of the partner's numbers, as its views write it
/// and the partner's state reads it (`MirrorsPage`, the single mirror view).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WireMirrorStatus {
    Pending,
    Mirrored,
    Refused,
}

/// **`GET /corridor/<P>/mirrors?from=<n>&limit=<l>` as a partner serves it,
/// and as this ledger reads it**: a page of the server's record of the
/// reader's line, how it handled the reader's numbers from `from` on, at most
/// `limit` of them (`k::CORRIDOR_WINDOW` at most), cut at the server's byte
/// bound: `mirrored` where it holds the record (below the watermark in a run,
/// ahead of it a record, a forward whose onward send was mirrored), `refused`
/// for a number below the watermark with none or marked refused ahead of it
/// (a forward whose onward send was refused or lost), `pending` for the rest,
/// inside the window or past it, a forward still waiting on its onward send
/// among them. The evidence a settlement carries, one page settling every
/// send in flight it names handled. Unknown fields are ignored.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct MirrorsPage {
    /// The reader: the chain whose sends these are.
    pub partner: String,
    /// The server: the chain that handled them.
    pub chain_id: String,
    /// The first number asked for.
    pub from: u64,
    /// The server's watermark on the reader's line.
    pub next_mirror: u64,
    pub rows: Vec<MirrorRow>,
    /// The protocol the server speaks, required, as on a sends page.
    pub protocol: u32,
}

/// One number on a mirrors page.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct MirrorRow {
    pub n: u64,
    pub status: WireMirrorStatus,
}

/// **The path of a page of the partner's record of this chain's line**: what
/// this ledger's settle duty asks, byte for byte, and what the settlement's
/// evidence must carry.
pub fn mirrors_page_path(reader: &str, from: u64, limit: u64) -> String {
    format!("/corridor/{reader}/mirrors?from={from}&limit={limit}")
}

/// A mirrors page path read back: the reader, `from` and `limit`, for a path
/// exactly as `mirrors_page_path` writes one, and nothing else (`None`).
pub fn parse_mirrors_page_path(path: &str) -> Option<(&str, u64, u64)> {
    let rest = path.strip_prefix("/corridor/")?;
    let (reader, query) = rest.split_once("/mirrors?from=")?;
    let (from, limit) = query.split_once("&limit=")?;
    let (from, limit): (u64, u64) = (from.parse().ok()?, limit.parse().ok()?);
    (path_safe(reader) && path == mirrors_page_path(reader, from, limit)).then_some((reader, from, limit))
}

/// **The evidence's path, held to a mirrors page of THIS chain's line**:
/// naming `chain_id` as the reader, asking at most `k::CORRIDOR_WINDOW`
/// numbers and at least one; `(from, limit)`. Anything else is evidence of
/// something else (`ET-COR-004`).
pub fn mirrors_page_path_of(chain_id: &str, evidence: &Evidence) -> Res<(u64, u64)> {
    let refused = Error(ET_COR_EVIDENCE);
    let (reader, from, limit) = parse_mirrors_page_path(&evidence.path).ok_or(refused)?;
    if reader != chain_id || limit == 0 || limit > k::CORRIDOR_WINDOW {
        return Err(refused);
    }
    Ok((from, limit))
}

#[derive(Deserialize)]
pub(super) struct WireValidator {
    pub(super) consensus_key: String,
    pub(super) power: u64,
}

/// The path a partner serves its validator set at: a small view of the chain
/// id and the set and nothing else, because every validator's node must serve
/// the same bytes for more than two thirds of the set to attest them.
pub const VALIDATORS_PATH: &str = "/network/validators";

/// `GET /network/validators` as a partner serves it. Unknown fields are
/// ignored, so the node may serve more than the state reads.
#[derive(Deserialize)]
pub(super) struct NetworkBody {
    pub(super) chain_id: String,
    pub(super) validators: Vec<WireValidator>,
}

/// The path a partner serves its unit at: its chain id and its `v_base` in its
/// own minor units and nothing else (`UnitBody`), a function of the ledger
/// alone, so every validator's node serves the same bytes.
pub const UNIT_PATH: &str = "/corridor/unit";

/// **`GET /corridor/unit` as a partner serves it, and as this ledger reads
/// it**: one struct for the server and the reader (the view builds it,
/// `edet_view::disclose::corridor_unit`; `partner_unit` parses it). Unknown
/// fields are ignored, so a node may serve more than the state reads.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct UnitBody {
    /// The chain that serves it.
    pub chain_id: String,
    /// Its `v_base` in its own minor units: a re-denomination by π multiplies
    /// it by π.
    pub v_base_minor: u64,
}

/// The partner's send as a transition reads it, after the body has said what
/// the transition claims of it.
pub(crate) struct SentOnPartner {
    pub(crate) beneficiary: Key,
    pub(crate) amount_minor: u64,
    pub(crate) day: u64,
    pub(crate) route: Vec<String>,
}

/// **What the partner says of its send number `n`**: in flight there, or given
/// up there.
pub(crate) enum OnPartner {
    /// `sent`: the mirror's to pay, the forward's to carry, or the refusal's
    /// after the wait.
    Sent(SentOnPartner),
    /// `lost`: its sender's ledger gave it up (`sweep_lost`, `enact_close`) and
    /// will refund it to nobody, so no signature here can make it a mirror. A
    /// refusal takes it at once; a mirror and a forward never.
    Lost,
}

/// **A page of the partner's line toward this chain, verified and read**:
/// the evidence verified against the set recorded for `partner`, the body a
/// `SendsPage` naming the partner as its server and this chain as its reader
/// (anything else `ET-COR-005`). The path is the caller's to hold to a page
/// (`page_path_of`, `covering_page_path`).
pub(super) fn partner_page(state: &State, partner: &str, corridor: &Corridor, evidence: &Evidence) -> Res<SendsPage> {
    let (body, _) = verify_evidence(partner, &corridor.partner_set, &evidence.path, evidence)?;
    read_page(state, partner, body)
}

/// A page of this chain's line as the partner served it, read off `body`:
/// the partner's, of this chain's line, under this protocol, or
/// `ET-COR-005`.
fn read_page(state: &State, partner: &str, body: &[u8]) -> Res<SendsPage> {
    let claim = Error(ET_COR_CLAIM);
    let page: SendsPage = serde_json::from_slice(body).map_err(|_| claim)?;
    if page.chain_id != partner || page.partner != state.chain_id || page.protocol != crate::codec::PROTOCOL_VERSION {
        return Err(claim);
    }
    Ok(page)
}

/// The page an evidence's body carries, read before its signatures are
/// checked: what the ingress screens a refusal and a forward by
/// (`screen_crank`). `apply` reads the same bytes once they verify
/// (`partner_page`).
pub(super) fn page_of_body(state: &State, partner: &str, evidence: &Evidence) -> Res<SendsPage> {
    read_page(state, partner, &evidence.body)
}

/// **The row numbered `n` on a page, read**: `sent` (with a beneficiary, an
/// amount and a route) or `lost` (and nothing else of it is read). A page
/// with no such row proves nothing about the number, and any other status is
/// a send the partner settled, which nothing here acts on (`ET-COR-005`).
pub(super) fn row_of(page: &SendsPage, n: u64) -> Res<OnPartner> {
    let claim = Error(ET_COR_CLAIM);
    let row = page.sends.iter().find(|row| row.n == n).ok_or(claim)?;
    read_row(row).ok_or(claim)
}

/// A row as a transition reads it, or `None` for one it cannot act on: a
/// status the partner settled, a beneficiary that is no key, an amount of
/// nothing or past the ceiling.
pub(super) fn read_row(row: &SendRow) -> Option<OnPartner> {
    match row.status {
        WireSendStatus::Sent => {}
        WireSendStatus::Lost => return Some(OnPartner::Lost),
        WireSendStatus::Mirrored | WireSendStatus::Refused | WireSendStatus::Refunded => return None,
    }
    let beneficiary = key_from_hex(&row.beneficiary)?;
    if row.amount_minor == 0 || row.amount_minor > k::MAX_AMOUNT_MINOR {
        return None;
    }
    Some(OnPartner::Sent(SentOnPartner {
        beneficiary,
        amount_minor: row.amount_minor,
        day: row.day,
        route: row.route.clone(),
    }))
}

/// **The partner's send `n`, verified and read** off a covering page: the
/// path a page of this chain's line that covers the number
/// (`covering_page_path`), the page `partner_page`, the row `row_of`.
pub(super) fn partner_send(
    state: &State,
    partner: &str,
    corridor: &Corridor,
    n: u64,
    evidence: &Evidence,
) -> Res<OnPartner> {
    covering_page_path(&state.chain_id, evidence, n)?;
    let page = partner_page(state, partner, corridor, evidence)?;
    row_of(&page, n)
}
