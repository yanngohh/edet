//! The corridor views: the open corridors, a corridor's sends and mirrors, and the access
//! rule each send is shown under.

use serde_json::{json, Value};

/// **`GET /corridors`**: the corridors this ledger holds as the ledger states
/// them (`edet_view::disclose::corridor_row`), a page of at most
/// `disclose::CORRIDORS_PAGE` rows in partner id order from the one past
/// `after` (`disclose::corridors_after`), so a hub joined to thousands of
/// ledgers is read a page at a time; and on each row the node's own word on
/// the partner's side of the corridor (`partner_fields`).
pub fn corridors_on(
    st: &edet_state::State,
    partner_rates: &std::collections::BTreeMap<String, crate::corridor::PartnerRate>,
    after: Option<&str>,
) -> Value {
    let mut listing = edet_view::disclose::corridors_after(st, after, edet_view::disclose::CORRIDORS_PAGE);
    if let Value::Array(rows) = &mut listing {
        for row in rows.iter_mut() {
            partner_fields(row, partner_rates);
        }
    }
    listing
}

/// **`GET /corridors/<partner>`**: one row of `corridors_on`, the body a
/// partner's corridor service reads beside the rate it pays (`corridor::Service`'s
/// rate duty) and a node asked for a route reads of each partner
/// (`corridor::Service::route_to`). `None` (a 404) where this ledger holds no
/// corridor to `partner`.
pub fn corridor_row_on(
    st: &edet_state::State,
    partner_rates: &std::collections::BTreeMap<String, crate::corridor::PartnerRate>,
    partner: &str,
) -> Option<Value> {
    let c = st.corridors.get(partner)?;
    let mut row = edet_view::disclose::corridor_row(partner, c);
    partner_fields(&mut row, partner_rates);
    Some(row)
}

/// **The node's word on the partner's side of a corridor**, set on a row of
/// `/corridors`: `partner_rate_ppb`, the rate the partner's ledger pays for
/// its corridor to us (its minor units per one of ours, times 10^9), and
/// `partner_forwarding`, whether the partner forwards onward to us (its
/// corridor's `forwarding` dial), each as this node's corridor service last
/// saw more than a third of the recorded set attest it
/// (`corridor::attested_rate`), `null` until it has and on a corridor that is
/// not open.
///
/// **Those two fields are the node's own word**, never the ledger's: this
/// ledger does not hold the partner's dials as state, two honest nodes may
/// have seen them at different moments, and a wallet shows them as an
/// estimate it cannot confirm ("about", unconfirmed), the seller consenting
/// to the exact figure. Every other field is a function of the ledger alone,
/// which is what a wallet compares across nodes.
fn partner_fields(row: &mut Value, partner_rates: &std::collections::BTreeMap<String, crate::corridor::PartnerRate>) {
    let open = row["status"] == "open";
    let seen = row["partner"]
        .as_str()
        .and_then(|p| partner_rates.get(p))
        .filter(|_| open)
        .copied();
    if let Value::Object(o) = row {
        o.insert("partner_rate_ppb".into(), json!(seen.map(|r| r.rate_ppb)));
        o.insert("partner_forwarding".into(), json!(seen.map(|r| r.forwarding)));
    }
}

/// **`GET /corridor/<partner>/send/<n>`**: this chain's send number `n` across
/// the corridor to `partner`, as the partner's validators read it to mirror or
/// forward it and as its sender and beneficiary follow it while it is in
/// flight. `None` (a 404) for a corridor that is not there and a number it has
/// not reached (`next_send` or past).
///
/// **Served to whom `corridor_send_access` admits, and to nobody else**: a
/// crossing is sealed like a domestic purchase. A partner validator reads it
/// in the clear and attested, exact, since its ledger parses these bytes and
/// must read the amount; the sender and the beneficiary read it sealed to the
/// key that asked. The body is a function of the ledger and nothing a node
/// holds beside it (no timestamp, no peer-specific field), so every validator
/// serves the same bytes and more than a third of the power can attest them.
/// A send in flight (`Corridor.in_flight`) is served from its record on its
/// contract row (`Contract.send`): its sender the row's debtor, `status`
/// `sent`, its `route` (the chains it goes on to past the partner) and, where
/// it is this ledger's forward of another partner's send, `forwarded_from`
/// (that partner and its number there).
///
/// **A number below `next_send` that is no longer in flight is served
/// `lost`**, the other fields zero or empty (`sender` 0, `beneficiary` "",
/// `amount_minor` and `day` 0, `route` empty, `forwarded_from` null: they
/// name nobody, and a refusal reads the status alone), to the partner's
/// validators only (`corridor_send_access`). That is not a lie about the
/// send the partner can ask after: the partner acts on a number of its window
/// it never handled (a mirror, a forward or a refusal of any other is
/// `ET-COR-003` there), and a send settled here was handled there first,
/// `mirrored` and `refunded` read off the partner's own record. So a number
/// the partner has not handled is, on this side, `sent` or given up, and a
/// send given up the partner refuses at once; a number it already passed
/// reads `lost` too, and nothing on its side acts on it. How a settled send
/// ended is its record's, on its row, which its sender reads in its list
/// (`corridor_sends_on`).
///
/// The partner's ledger reads this chain's line by the PAGE
/// (`corridor_sends_page_on`), one row a number in the same words; this view
/// is one number for its parties, and for a partner validator that asks after
/// one.
pub fn corridor_send_on(st: &edet_state::State, partner: &str, n: u64) -> Option<Value> {
    let corridor = st.corridors.get(partner)?;
    (n < corridor.next_send).then(|| {
        let row = send_row(st, corridor, n);
        json!({
            "partner": partner,
            "chain_id": st.chain_id,
            "n": row.n,
            "sender": row.sender,
            "beneficiary": row.beneficiary,
            "amount_minor": row.amount_minor,
            "day": row.day,
            "status": row.status,
            "route": row.route,
            "forwarded_from": row.forwarded_from,
        })
    })
}

/// A send's status in the vocabulary both ledgers share
/// (`corridor::WireSendStatus`).
fn wire_status(status: edet_state::types::SendStatus) -> edet_state::corridor::WireSendStatus {
    use edet_state::corridor::WireSendStatus;
    use edet_state::types::SendStatus;
    match status {
        SendStatus::Sent => WireSendStatus::Sent,
        SendStatus::Mirrored => WireSendStatus::Mirrored,
        SendStatus::Refused => WireSendStatus::Refused,
        SendStatus::Refunded => WireSendStatus::Refunded,
        SendStatus::Lost => WireSendStatus::Lost,
    }
}

/// **Where a send is this ledger's forward**, as the wire names it: the chain
/// the payment came in from, read off the inbound row (`Member.corridor`),
/// and its number there. `None` for a send of this ledger's own members, and
/// for an inbound row that names no corridor (which the audit refuses).
fn forwarded_from(
    st: &edet_state::State,
    record: &edet_state::types::SendRecord,
) -> Option<edet_state::corridor::ForwardedFrom> {
    let (row, n) = record.forwarded_from?;
    let partner = st.members.get(&row)?.corridor.clone()?;
    Some(edet_state::corridor::ForwardedFrom { partner, n })
}

/// The record of the send in flight numbered `n` on `corridor`, with the
/// member that made it (its contract row's debtor).
fn in_flight_record<'a>(
    st: &'a edet_state::State,
    corridor: &edet_state::types::Corridor,
    n: u64,
) -> Option<(edet_state::types::MemberId, &'a edet_state::types::SendRecord)> {
    let id = corridor.in_flight.get(&n)?;
    let contract = st.contracts.get(id)?;
    Some((contract.debtor, contract.send.as_ref()?))
}

/// One number of a corridor's line as a page row (`corridor::SendRow`): a
/// send in flight as its record says it, or, for a number below `next_send`
/// no longer in flight, `lost` with the other fields zero or empty.
fn send_row(st: &edet_state::State, corridor: &edet_state::types::Corridor, n: u64) -> edet_state::corridor::SendRow {
    use edet_state::corridor::{SendRow, WireSendStatus};
    match in_flight_record(st, corridor, n) {
        Some((sender, send)) => SendRow {
            n,
            sender,
            beneficiary: crate::block::hex32(&send.beneficiary),
            amount_minor: send.amount_minor,
            day: send.day,
            status: wire_status(send.status),
            route: send.route.clone(),
            forwarded_from: forwarded_from(st, send),
        },
        None => SendRow {
            n,
            sender: 0,
            beneficiary: String::new(),
            amount_minor: 0,
            day: 0,
            status: WireSendStatus::Lost,
            route: Vec::new(),
            forwarded_from: None,
        },
    }
}

/// **The most bytes a page of sends or of mirrors holds**
/// (`corridor_sends_page_on`, `corridor_mirrors_page_on`): half of what one
/// envelope may carry (`block::MAX_TX_BYTES`), since the page is the evidence
/// a mirror, a forward, a refusal and a settlement carry and the rest of the
/// envelope is the attestations (at most a third of a recorded set,
/// `MAX_PARTNER_SET`, a key, a height and a signature each) and the
/// transaction's own fields. A send row is under two hundred bytes and a
/// mirror row about thirty, so a page holds forty sends or two hundred and
/// fifty numbers at the least, and a window of the partner's line
/// (`k::CORRIDOR_WINDOW`) is read in a few dozen pages at the most.
pub const SENDS_PAGE_BYTES: usize = crate::block::MAX_TX_BYTES / 2;

/// **`GET /corridor/<partner>/sends?from=<n>&limit=<l>`**: a page of this
/// chain's line across the corridor to `partner`, as the partner's validators
/// read it to mirror, forward and refuse what is on it (`corridor::SendsPage`,
/// the struct its ledger parses): the numbers from `from` on, at most `limit`
/// of them (`k::CORRIDOR_WINDOW` at most, or a 404, as for a corridor that is
/// not there) and never past `next_send`, each as `corridor_send_on` serves
/// it (a number no longer in flight `lost`), **cut where the next row would
/// take the page past `SENDS_PAGE_BYTES`**, so the partner finds the number it
/// wants on a later page where this one ends before it. A page past
/// `next_send` is empty and says so, which is how a reader learns the line's
/// end.
///
/// A function of the ledger alone, built the same on every validator, so more
/// than a third of the power attests one body; served to the recorded partner
/// validators only, in the clear (`http::corridor_sends_page`): a page names
/// every party of every send on it, so no party is a reader of it.
pub fn corridor_sends_page_on(
    st: &edet_state::State,
    partner: &str,
    from: u64,
    limit: u64,
) -> Option<edet_state::corridor::SendsPage> {
    let corridor = st.corridors.get(partner)?;
    if limit == 0 || limit > edet_kernel::constants::CORRIDOR_WINDOW {
        return None;
    }
    let mut page = edet_state::corridor::SendsPage {
        partner: partner.to_string(),
        chain_id: st.chain_id.clone(),
        protocol: edet_state::codec::PROTOCOL_VERSION,
        from,
        next_send: corridor.next_send,
        sends: Vec::new(),
    };
    let mut size = serde_json::to_vec(&page).map_or(0, |b| b.len());
    let end = from.saturating_add(limit).min(corridor.next_send);
    for n in from..end {
        let row = send_row(st, corridor, n);
        let bytes = serde_json::to_vec(&row).map_or(0, |b| b.len()) + 1;
        if size + bytes > SENDS_PAGE_BYTES {
            break;
        }
        size += bytes;
        page.sends.push(row);
    }
    Some(page)
}

/// **`GET /corridor/<partner>/mirrors?from=<n>&limit=<l>`**: a page of how
/// this chain handled the partner's line (`corridor::MirrorsPage`, the struct
/// the partner's ledger parses), the evidence a settlement there carries:
/// for every number of `[from, from + limit)` (`limit` in
/// `1..=k::CORRIDOR_WINDOW`, else a 404, as for a corridor that is not there)
/// the status `corridor::handling_of` gives it, `mirrored`, `refused` or
/// `pending` (a number not reached, inside the window and not handled, or
/// forwarded and waiting on its onward send's word), and the watermark
/// `next_mirror`. **Cut where the next row would take the page past
/// `SENDS_PAGE_BYTES`**, so a reader finds a number missing and asks the next
/// page from it.
///
/// A function of the ledger alone, so every validator serves the same bytes
/// and more than a third of the power attests one body; served to the
/// recorded partner validators only, in the clear
/// (`http::corridor_mirrors_page`): it names no party, and the partner's
/// ledger parses the exact bytes.
pub fn corridor_mirrors_page_on(
    st: &edet_state::State,
    partner: &str,
    from: u64,
    limit: u64,
) -> Option<edet_state::corridor::MirrorsPage> {
    use edet_state::corridor::{handling_of, MirrorRow, MirrorsPage};
    let corridor = st.corridors.get(partner)?;
    if limit == 0 || limit > edet_kernel::constants::CORRIDOR_WINDOW {
        return None;
    }
    let mut page = MirrorsPage {
        partner: partner.to_string(),
        chain_id: st.chain_id.clone(),
        protocol: edet_state::codec::PROTOCOL_VERSION,
        from,
        next_mirror: corridor.next_mirror,
        rows: Vec::new(),
    };
    let mut size = serde_json::to_vec(&page).map_or(0, |b| b.len());
    for n in from..from.saturating_add(limit) {
        let row = MirrorRow { n, status: handling_of(corridor, n) };
        let bytes = serde_json::to_vec(&row).map_or(0, |b| b.len()) + 1;
        if size + bytes > SENDS_PAGE_BYTES {
            break;
        }
        size += bytes;
        page.rows.push(row);
    }
    Some(page)
}

/// **`GET /corridor/<partner>/sends/<member>`**: the sends one member made
/// across the corridor to `partner` that this ledger still holds, in this
/// ledger's order: the sends in flight it made (`Corridor.waiting`) and
/// the member's contract rows that carry a send on this corridor's row
/// (`Contract.send`), settled or lost, kept as the row is kept. Each is
/// `{n, status, amount_minor, day, beneficiary, route, forwarded_from}`, the
/// status in the partner's vocabulary (`sent`, `mirrored`, `refused`,
/// `refunded`, `lost`). How a wallet follows the payment it signed by its
/// number. `None` (a 404) for a corridor that is not there; a member with no
/// sends is an empty list. Served to the member's own credential only, sealed
/// to its key, as its purchases are; deterministic.
pub fn corridor_sends_on(st: &edet_state::State, partner: &str, member: edet_state::types::MemberId) -> Option<Value> {
    let corridor = st.corridors.get(partner)?;
    let mut sends: std::collections::BTreeMap<u64, &edet_state::types::SendRecord> = Default::default();
    // The member's sends in flight, by the corridor's index of them by sender
    // (`Corridor.waiting`), never the line.
    for n in corridor.waiting.get(&member).into_iter().flatten() {
        if let Some((sender, send)) = in_flight_record(st, corridor, *n) {
            if sender == member {
                sends.insert(*n, send);
            }
        }
    }
    // The member's rows by the index, or by the book while the index is
    // stale (`Contracts::rows_of`).
    let rows: Vec<&edet_state::types::Contract> = match st.contracts.rows_of(member) {
        Some(ids) => ids.filter_map(|id| st.contracts.get(&id).map(|c| &**c)).collect(),
        None => st.contracts.values().map(|c| &**c).filter(|c| c.debtor == member).collect(),
    };
    for c in rows {
        if let Some(send) = c.send.as_ref().filter(|s| s.row == corridor.row) {
            sends.entry(send.n).or_insert(send);
        }
    }
    Some(Value::Array(
        sends
            .into_iter()
            .map(|(n, send)| {
                json!({
                    "n": n,
                    "status": wire_status(send.status),
                    "amount_minor": send.amount_minor,
                    "day": send.day,
                    "beneficiary": crate::block::hex32(&send.beneficiary),
                    "route": send.route,
                    "forwarded_from": forwarded_from(st, send),
                })
            })
            .collect(),
    ))
}

/// **`GET /corridor/<partner>/mirror/<n>`**: how this chain handled the
/// partner's send number `n`, by the one definition the mirrors page serves
/// (`corridor::handling_of`): `mirrored` where it holds the record (a run
/// below the watermark, a record ahead of it), `refused` for a number below
/// the watermark in no run or marked refused ahead of it, `pending` for the
/// rest, inside the window or past it, and for a number forwarded and waiting
/// on its onward send's word. Served to the partner's validators only, in the
/// clear and attested, with the determinism of `corridor_send_on`; the
/// partner's ledger settles on the page (`corridor_mirrors_page_on`), and
/// this is one number of it for a reader that asks after one.
///
/// **A refusal keeps no record past its place in the window**
/// (`Corridor.refused` marks it until the watermark passes), so `refused` is
/// what a number below the watermark in no run reads as. A run of mirrored
/// numbers below the watermark is kept two retentions (`corridor::prune`), a
/// record ahead of it whatever its age, and the partner marks a send it has
/// not settled lost after one (`corridor::sweep_lost`), so every settlement
/// the partner can still make reads a mirrored send as mirrored.
pub fn corridor_mirror_on(st: &edet_state::State, partner: &str, n: u64) -> Option<Value> {
    let corridor = st.corridors.get(partner)?;
    let status = edet_state::corridor::handling_of(corridor, n);
    Some(json!({ "chain_id": st.chain_id, "partner": partner, "n": n, "status": status }))
}

/// **Whether `reader` may read this chain's send `n` to `partner`**
/// (`corridor_send_on`): a validator of the partner set the corridor records
/// (`auth::CorridorReader::Partner`, checked against that set when the
/// credential was admitted), and, while the send is in flight, its sender by
/// any of its keys or its beneficiary, by the key or by the member it names (a
/// key it signs with, or one a rotation retired, which names it for good, as
/// the mirror reads it).
/// Nobody else, and no send is nobody's to read: an absent number and a
/// refused reader are both a 404, so the answer does not say whether `n`
/// exists. A number below `next_send` no longer in flight names no party,
/// and is served (`lost`) to the partner's validators alone.
pub(crate) fn corridor_send_access(
    st: &edet_state::State,
    partner: &str,
    n: u64,
    reader: &crate::serve::auth::CorridorReader,
) -> bool {
    use crate::serve::auth::CorridorReader;
    let Some(corridor) = st.corridors.get(partner) else {
        return false;
    };
    let Some((sender, send)) = in_flight_record(st, corridor, n) else {
        return matches!(reader, CorridorReader::Partner) && n < corridor.next_send;
    };
    match reader {
        CorridorReader::Anonymous => false,
        CorridorReader::Partner => true,
        CorridorReader::Party { member, key } => {
            *key == send.beneficiary
                || member.is_some_and(|id| {
                    id == sender || st.members.get(&id).is_some_and(|m| m.holds_key(&send.beneficiary))
                })
        }
    }
}

/// **What a lying validator serves** in place of a corridor view's body
/// (`serve::Faults::corridor_lie`, harness only): the amount doubled, the
/// status turned and a chain appended to the route on a send and on every
/// row of a page of sends, and every status turned on a page of mirrors, so
/// the body is valid JSON its attestation signs and that no honest validator
/// serves.
pub(crate) fn corridor_lie(mut body: Value) -> Value {
    if let Some(rows) = body["sends"].as_array_mut() {
        for row in rows.iter_mut() {
            *row = corridor_lie(row.take());
        }
        return body;
    }
    if let Some(rows) = body["rows"].as_array_mut() {
        for row in rows.iter_mut() {
            *row = turned(row.take());
        }
        return body;
    }
    if let Some(amount) = body["amount_minor"].as_u64() {
        body["amount_minor"] = json!(amount.saturating_mul(2));
    }
    if let Some(route) = body["route"].as_array_mut() {
        route.push(json!("edet-liar"));
    }
    turned(body)
}

/// A corridor body's `status` turned to another the lying validator serves.
fn turned(mut body: Value) -> Value {
    let turned = match body["status"].as_str() {
        Some("mirrored") => "refused",
        Some(_) => "mirrored",
        None => return body,
    };
    body["status"] = json!(turned);
    body
}
