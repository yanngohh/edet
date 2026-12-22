//! The corridor transitions: a send, its mirror, its refusal, its settlement,
//! a hub's forward, and the partner's unit and validator set.

use ed25519_dalek::VerifyingKey;

use edet_kernel::constants as k;

use crate::apply::{member, Sponsor};
use crate::errors::*;
use crate::sale::{purchase, Mode, Spec};
use crate::state::State;
use crate::types::*;

use super::evidence::{height_min, set_of_body, verify_evidence, verify_evidence_at, vouched_by_attesters};
use super::sweep::{stale_cap, stale_waiting};
use super::window::{
    advance, entered_day, fold_mirrored, path_safe, priced, rerated, route_holds, unhandled, unit_step_holds,
};
use super::wire::{
    mirrors_page_path_of, page_path_of, partner_page, partner_send, read_row, MirrorsPage, SendRow, SendsPage,
    UnitBody, WireMirrorStatus, WireSendStatus, UNIT_PATH, VALIDATORS_PATH,
};
use super::{in_trust, open_corridor, trusted_corridor, OnPartner, Quorum, SentOnPartner, MAX_PARTNER_SET};

/// **Write the record of a send just booked on `contract`** and give it the
/// next number on the corridor to `partner`: the row's `send`, the in-flight
/// index and the sender's own set. Beside a purchase that succeeded.
#[allow(clippy::too_many_arguments)]
fn record_send(
    state: &mut State,
    partner: &str,
    contract: ContractId,
    sender: MemberId,
    beneficiary: Key,
    amount_minor: u64,
    route: Vec<String>,
    forwarded_from: Option<(MemberId, u64)>,
) -> Res<u64> {
    let day = state.calendar_epoch(state.epoch);
    let corridor = state.corridors.get_mut(&partner.to_string()).ok_or(Error(ET_COR_NOT_OPEN))?;
    let n = corridor.next_send;
    corridor.next_send += 1;
    corridor.in_flight.insert(n, contract);
    corridor.waiting.entry(sender).or_default().insert(n);
    let row = corridor.row;
    crate::apply::contract_mut(state, contract)?.send =
        Some(SendRecord { row, n, beneficiary, amount_minor, day, status: SendStatus::Sent, route, forwarded_from });
    Ok(n)
}

/// **A send leaves flight**: its record says `status`, the index and the
/// sender's set drop it, and where it was a hub's forward the inbound
/// number's pending forward folds as mirrored or refused
/// (`resolve_forward`); a send lost reads refused there, since the inbound
/// row, its sender, bore it.
pub(super) fn close_send(
    state: &mut State,
    partner: &str,
    n: u64,
    contract: ContractId,
    status: SendStatus,
) -> Res<()> {
    let sender = state.contracts.get(&contract).map(|c| c.debtor);
    let forwarded_from = {
        let record = crate::apply::contract_mut(state, contract)?
            .send
            .as_mut()
            .ok_or(Error(ET_COR_ORDER))?;
        record.status = status;
        record.forwarded_from
    };
    let corridor = state.corridors.get_mut(&partner.to_string()).ok_or(Error(ET_COR_NOT_OPEN))?;
    corridor.in_flight.remove(&n);
    if let Some(sender) = sender {
        if let Some(set) = corridor.waiting.get_mut(&sender) {
            set.remove(&n);
            if set.is_empty() {
                corridor.waiting.remove(&sender);
            }
        }
    }
    if let Some((in_row, n0)) = forwarded_from {
        resolve_forward(state, in_row, n0, status == SendStatus::Mirrored);
    }
    Ok(())
}

/// **A hub's forward of the partner's number `n0`, resolved** by the word on
/// its onward send: `mirrored`, or refused (a refused or lost onward send).
/// Ahead of the watermark it becomes a mirrored record or a refused mark,
/// which `advance` passes as any; below it, a mirrored number folds into the
/// runs and a refused one leaves no record, as a refusal leaves none. The
/// inbound corridor is the row's (`Member.corridor`), whatever id it is
/// repointed to; a number nobody holds pending is nothing to resolve.
fn resolve_forward(state: &mut State, in_row: MemberId, n0: u64, mirrored: bool) {
    let epoch = state.epoch;
    let Some(partner) = state.members.get(&in_row).and_then(|m| m.corridor.clone()) else { return };
    let Some(corridor) = state.corridors.get_mut(&partner) else { return };
    if corridor.forwards.remove(&n0).is_none() {
        return;
    }
    let ahead = n0 >= corridor.next_mirror;
    match (mirrored, ahead) {
        (true, true) => {
            corridor.handled.insert(n0, Handled { epoch });
        }
        (true, false) => fold_mirrored(corridor, n0, epoch),
        (false, true) => {
            corridor.refused.insert(n0);
        }
        (false, false) => {}
    }
}

// ------------------------------------------------------------ transitions --

/// `Tx::CorridorSend`. The purchase first, which refuses before it writes,
/// then the number it takes: the record is written beside a write that
/// succeeded, on the purchase's own row.
#[allow(clippy::too_many_arguments)]
pub(crate) fn send(
    state: &mut State,
    sender: MemberId,
    partner: &str,
    beneficiary: Key,
    amount: f64,
    maturity_epochs: u64,
    route: &[String],
    signers: &[Key],
) -> Res<()> {
    let corridor = open_corridor(state, partner)?;
    let row = corridor.row;
    member(state, sender)?;
    // The path the partner is asked to attest carries this chain's id.
    if !path_safe(&state.chain_id) {
        return Err(Error(ET_COR_NOT_OPEN));
    }
    // A payment to a key nobody can sign for could only be refused after the
    // wait, and holds a place in the partner's window until then.
    if VerifyingKey::from_bytes(&beneficiary).is_err() {
        return Err(Error(ET_ADM_BAD_KEYS));
    }
    route_holds(state, partner, route)?;
    // **The sender's signature before its stale sends are counted**: a
    // member's sends are its own to read, and the cap answered first would
    // tell any signer how many of another member's payments wait.
    crate::apply::require_signed(state, sender, signers)?;
    let today = state.calendar_epoch(state.epoch);
    if stale_waiting(state, corridor, sender, today) >= stale_cap(state, sender) {
        return Err(Error(ET_COR_BUSY));
    }
    // **The floor the mirror has**: an amount that floors to nothing, or to
    // dust, is refused before it takes a number, since the partner could not
    // book it (`mirror`) and would only refuse it after the wait.
    let minor = (amount > state.params.dust && State::amount_representable(amount))
        .then(|| State::to_minor(amount))
        .filter(|&m| m > state.params.dust_minor());
    let contract = purchase(
        state,
        Spec {
            seller: Party::Member(row),
            buyer: Party::Member(sender),
            amount: minor,
            maturity_epochs,
            arb: None,
            pays_a_debt: false,
            mode: Mode::Send,
            offline: None,
            not_after: 0,
        },
        signers,
        None,
    )?
    .ok_or(Error(ET_COR_NOT_OPEN))?;
    record_send(state, partner, contract, sender, beneficiary, minor.unwrap_or(0), route.to_vec(), None)?;
    Ok(())
}

/// **Whether a mirror is one the corridor may take and says what it
/// claims**: the corridor open, the number one of the window not yet handled
/// (`unhandled`, `ET-COR-003`), the rate the seller signed the one in force
/// (`ET-COR-014`), the evidence verified against the recorded set and naming
/// this send as `sent` with an empty route (a send the partner marked lost
/// is mirrored never, and one routed on is a forward's, `ET-COR-005`), and
/// the seller the beneficiary and nobody else. **And whatever else the
/// dispatch refuses on that the state shows**: a seller that has exited, a
/// key spoken for that its holder signed, a first payment to a key with no
/// row under the seat unit (`ET-COR-011`), an amount at dust or past the
/// ceiling, and a term the mirror's remainder books under that is outside
/// the bounds. Everything `mirror` refuses on before it prices anything,
/// asked by the bond gate too (`bond::mirror_row`), so that the corridor
/// row's budget is spent only on a mirror that can apply. What it cannot
/// see is only whether a suspended seller's booked remainder is left an IOU,
/// which the row's cover decides: the seller bears that gate charge
/// (`VettedMirror`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn vet_mirror(
    state: &State,
    partner: &str,
    n: u64,
    rate_ppb: u64,
    evidence: &Evidence,
    seller: &Party,
    maturity_epochs: u64,
    signers: &[Key],
) -> Res<VettedMirror> {
    let corridor = trusted_corridor(state, partner)?;
    if !unhandled(corridor, n) {
        return Err(Error(ET_COR_ORDER));
    }
    // A discharge is authorised by the party who loses: the seller signed the
    // figure at one rate, and a rate vote, a unit followed or a
    // re-denomination enacted before the block would pay it another.
    if rate_ppb != corridor.rate_ppb {
        return Err(Error(ET_COR_RATE));
    }
    let OnPartner::Sent(sent) = partner_send(state, partner, corridor, n, evidence)? else {
        return Err(Error(ET_COR_CLAIM));
    };
    if !sent.route.is_empty() {
        return Err(Error(ET_COR_CLAIM));
    }
    // The seller is the beneficiary and nobody else: a key by itself, a member
    // by a key that names it — one it signs with, or one a rotation retired,
    // which names it for good.
    let named = match seller {
        Party::Key(k) => *k == sent.beneficiary,
        Party::Member(id) => {
            member(state, *id)?;
            state.member_of_key(&sent.beneficiary) == Some(*id)
        }
    };
    if !named {
        return Err(Error(ET_COR_CLAIM));
    }
    // What the dispatch refuses on that this state shows. Seats are a stock on
    // the reach that pays them: a first payment to a key with no row is at
    // least the seat unit, or dust sends to fresh keys would farm them at the
    // partner's price. At or under dust it books nothing, and past the
    // ceiling it is no amount.
    let id = match seller {
        Party::Key(k) => state.member_of_key(k),
        Party::Member(id) => Some(*id),
    };
    let paid = priced(corridor.rate_ppb, sent.amount_minor);
    if id.is_none() && paid < state.seat_price_minor() as u128 {
        return Err(Error(ET_COR_SEAT));
    }
    let amount = u64::try_from(paid)
        .ok()
        .filter(|&a| a > state.params.dust_minor() && a <= k::MAX_AMOUNT_MINOR)
        .ok_or(Error(ET_CTR_BAD_AMOUNT))?;
    let mut suspended = false;
    if let Some(id) = id {
        match member(state, id)?.status {
            MemberStatus::Active => {}
            MemberStatus::Suspended => suspended = true,
            _ => return Err(Error(ET_MEM_NOT_ACTIVE)),
        }
    } else if let Party::Key(k) = seller {
        // The signature before the claim: only the key's holder learns that
        // it is spoken for (`apply::resolve`), so an unsigned key is left to
        // the dispatch, which refuses it as unsigned.
        if signers.contains(k) && crate::apply::key_is_claimed(state, k) {
            return Err(Error(ET_ADM_DUP_KEY));
        }
    }
    let remainder = crate::sale::mirror_term(state, id, corridor.row, amount, maturity_epochs)?;
    // Only a booked remainder can be the IOU a suspended seller may not be
    // left; a mirror the row's balance and the seller's IOUs pay whole books
    // nothing and applies for a suspended seller as for any other.
    let suspended = suspended && remainder > state.params.dust_minor();
    Ok(VettedMirror { row: corridor.row, amount, suspended })
}

/// What `vet_mirror` found: the corridor row that pays, the amount the seller
/// is paid here (the ledger's figure at the rate in force) and whether the
/// seller is suspended and the mirror books a remainder.
pub(crate) struct VettedMirror {
    pub row: MemberId,
    pub amount: u64,
    /// A suspended seller may be paid but not left an IOU. Only a remainder
    /// above dust is booked, and the row's cover decides whether that is
    /// covered, which the gate cannot see: the seller, not the row, bears the
    /// gate's charge (`bond::mirror_row`). A suspended seller whose mirror
    /// books nothing is paid by the row like any other.
    pub suspended: bool,
}

/// `Tx::CorridorMirror`. The window, the rate signed and evidence before any
/// write; the seat of a newcomer is taken last, on the reach of whoever the
/// gate billed (the corridor row, where it can bear it). **The seller is paid
/// the partner's amount at the rate it signed**, which is the corridor's rate
/// in force or nothing is (`priced`, `ET-COR-014`), and a key with no row is
/// seated only by a payment here of at least the seat unit. The record is
/// written and the watermark moved past whatever prefix is now handled whole
/// (`advance`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn mirror(
    state: &mut State,
    partner: &str,
    n: u64,
    evidence: &Evidence,
    seller: Party,
    maturity_epochs: u64,
    rate_ppb: u64,
    signers: &[Key],
    sponsor: Option<Sponsor>,
) -> Res<()> {
    let VettedMirror { row, amount, .. } =
        vet_mirror(state, partner, n, rate_ppb, evidence, &seller, maturity_epochs, signers)?;
    purchase(
        state,
        Spec {
            seller,
            buyer: Party::Member(row),
            amount: Some(amount),
            maturity_epochs,
            arb: None,
            pays_a_debt: false,
            mode: Mode::Mirror,
            offline: None,
            not_after: 0,
        },
        signers,
        sponsor.or(Some(Sponsor { id: row, drawn_for: None })),
    )?;
    let (epoch, today) = (state.epoch, state.calendar_epoch(state.epoch));
    let corridor = state.corridors.get_mut(&partner.to_string()).ok_or(Error(ET_COR_NOT_OPEN))?;
    corridor.handled.insert(n, Handled { epoch });
    advance(corridor, today);
    Ok(())
}

/// **Whether the partner's send, naming `beneficiary` for `amount_minor` in
/// the partner's unit, can never be mirrored here** over the corridor to
/// `partner`, by the predicates `mirror` refuses on, whatever the beneficiary
/// signs: a key that is no point on the curve, so nobody can sign for it; a
/// member that has exited or is suspended, or a corridor row; a key spoken for
/// by a rotation waiting out its veto window or by a consensus key, which
/// cannot be seated; and, on what the amount pays here at the corridor's rate
/// (`priced`), a key with no row paid less than the seat unit (`ET-COR-011`),
/// or an amount at or under dust, which books nothing, or past the ceiling. A
/// refusal of such a send does not wait: no signature in the wait could have
/// made it a mirror, and a send that cannot be mirrored holds a place in the
/// window. No corridor to `partner` mirrors nothing.
pub fn cannot_mirror(state: &State, partner: &str, beneficiary: &Key, amount_minor: u64) -> bool {
    let paid = priced(state.corridors.get(partner).map_or(0, |c| c.rate_ppb), amount_minor);
    if VerifyingKey::from_bytes(beneficiary).is_err()
        || paid <= state.params.dust_minor() as u128
        || paid > k::MAX_AMOUNT_MINOR as u128
    {
        return true;
    }
    match state.member_of_key(beneficiary) {
        Some(id) => state
            .members
            .get(&id)
            .is_none_or(|m| m.corridor.is_some() || matches!(m.status, MemberStatus::Exited | MemberStatus::Suspended)),
        None => crate::apply::key_is_claimed(state, beneficiary) || paid < state.seat_price_minor() as u128,
    }
}

/// **Whether the partner's send, routed on, can never be forwarded here**
/// over the corridor to `partner`, whatever a vote or a payment on this
/// ledger does within the wait: a key that is no point on the curve, an
/// amount that floors to dust or past the ceiling at this corridor's rate
/// (`priced`), a route that cannot stand from here (`route_holds`), or a
/// next chain whose corridor here is closed, which is final. A refusal of
/// such a send does not wait. What CAN be mended — a corridor to
/// the next chain not open or not forwarding (`ET-COR-015`), the inbound row
/// short of the amount (`ET-COR-002`), its stale forwards at the cap
/// (`ET-COR-012`) — waits, as a mirror the row cannot yet pay waits.
pub fn cannot_forward(state: &State, partner: &str, beneficiary: &Key, amount_minor: u64, route: &[String]) -> bool {
    let paid = priced(state.corridors.get(partner).map_or(0, |c| c.rate_ppb), amount_minor);
    // A closed corridor is final for its id: no vote reopens it.
    let next_closed = route
        .first()
        .and_then(|next| state.corridors.get(next))
        .is_some_and(|c| c.status == CorridorStatus::Closed);
    VerifyingKey::from_bytes(beneficiary).is_err()
        || paid <= state.params.dust_minor() as u128
        || paid > k::MAX_AMOUNT_MINOR as u128
        || route_holds(state, partner, route).is_err()
        || next_closed
}

/// **Whether a forward is one the corridor may take and says what it
/// claims**: the corridor open, the number one of the window not yet handled
/// (`ET-COR-003`), the evidence verified and naming this send as `sent` with
/// a route (`ET-COR-005` otherwise: lost, or a mirror's), the route standing
/// from here (`ET-COR-016`) and its next chain an open corridor of this
/// ledger whose forwarding dial is on (`ET-COR-015`). Everything `forward`
/// refuses on before it prices anything, asked by the bond gate too
/// (`bond::mirror_row`): the inbound row and the outbound row, the send and
/// the chain it goes on to.
pub(crate) fn vet_forward(
    state: &State,
    partner: &str,
    n: u64,
    evidence: &Evidence,
) -> Res<(MemberId, MemberId, SentOnPartner, String)> {
    let corridor = trusted_corridor(state, partner)?;
    if !unhandled(corridor, n) {
        return Err(Error(ET_COR_ORDER));
    }
    let OnPartner::Sent(sent) = partner_send(state, partner, corridor, n, evidence)? else {
        return Err(Error(ET_COR_CLAIM));
    };
    if sent.route.is_empty() {
        return Err(Error(ET_COR_CLAIM));
    }
    route_holds(state, partner, &sent.route)?;
    let next = sent.route[0].clone();
    let onward = match state.corridors.get(&next) {
        Some(c) if c.status == CorridorStatus::Open && c.forwarding => c,
        _ => return Err(Error(ET_COR_NO_FORWARD)),
    };
    Ok((corridor.row, onward.row, sent, next))
}

/// `Tx::CorridorForward`. The window, the evidence, the route and the dial
/// before any write (`vet_forward`); then **the inbound row buys from the
/// outbound row** the partner's amount at this corridor's rate, floored
/// (`priced`; nothing or dust books nothing, `ET-CTR-004`), funded only and
/// staking nobody (`Mode::Forward`), the inbound row's stale forwards on the
/// outbound corridor under their cap (`ET-COR-012`); a send of this ledger's
/// own is recorded on the purchase's row toward the next chain, the rest of
/// the route with it, at the chain's term; and the partner's number is
/// handled at once, pending that send's word (`Corridor.forwards`), the
/// watermark moved past whatever prefix is now handled whole.
pub(crate) fn forward(state: &mut State, partner: &str, n: u64, evidence: &Evidence) -> Res<()> {
    let (in_row, out_row, sent, next) = vet_forward(state, partner, n, evidence)?;
    let paid = priced(open_corridor(state, partner)?.rate_ppb, sent.amount_minor);
    let amount = u64::try_from(paid)
        .ok()
        .filter(|&a| a > state.params.dust_minor() && a <= k::MAX_AMOUNT_MINOR);
    let today = state.calendar_epoch(state.epoch);
    let onward = open_corridor(state, &next)?;
    if stale_waiting(state, onward, in_row, today) >= stale_cap(state, in_row) {
        return Err(Error(ET_COR_BUSY));
    }
    let term = state.params.min_maturity_epochs;
    let contract = purchase(
        state,
        Spec {
            seller: Party::Member(out_row),
            buyer: Party::Member(in_row),
            amount,
            maturity_epochs: term,
            arb: None,
            pays_a_debt: false,
            mode: Mode::Forward,
            offline: None,
            not_after: 0,
        },
        &[],
        None,
    )?
    .ok_or(Error(ET_COR_NOT_OPEN))?;
    let m = record_send(
        state,
        &next,
        contract,
        in_row,
        sent.beneficiary,
        amount.unwrap_or(0),
        sent.route[1..].to_vec(),
        Some((in_row, n)),
    )?;
    let corridor = state.corridors.get_mut(&partner.to_string()).ok_or(Error(ET_COR_NOT_OPEN))?;
    corridor.forwards.insert(n, Forward { row: out_row, m });
    advance(corridor, today);
    Ok(())
}

/// **Whether the refusal of the partner's send on `row` is due** on calendar
/// day `today`: the partner marked it lost; it provably cannot be mirrored
/// (`cannot_mirror`) or, routed on, forwarded (`cannot_forward`); or
/// `k::CORRIDOR_WAIT_DAYS` have passed since the later of its day and the day
/// its number entered the window (`entered_day`). `None` for a row nothing
/// here acts on (a status the partner settled). `Some(false)` is a send
/// inside its wait.
pub fn refusal_due(state: &State, partner: &str, corridor: &Corridor, row: &SendRow, today: u64) -> Option<bool> {
    let Some(on) = read_row(row) else {
        // A key that is no key, or an amount that is none: nobody could ever
        // sign for it, and the wait would mend nothing.
        return matches!(row.status, WireSendStatus::Sent).then_some(true);
    };
    let sent = match on {
        OnPartner::Lost => return Some(true),
        OnPartner::Sent(sent) => sent,
    };
    let blocked = if sent.route.is_empty() {
        cannot_mirror(state, partner, &sent.beneficiary, sent.amount_minor)
    } else {
        cannot_forward(state, partner, &sent.beneficiary, sent.amount_minor, &sent.route)
    };
    let from = sent.day.max(entered_day(corridor, row.n));
    Some(blocked || today >= from.saturating_add(k::CORRIDOR_WAIT_DAYS))
}

/// `Tx::CorridorRefuse`: every number of the window not yet handled that the
/// page names and whose refusal is due (`refusal_due`), passed and not
/// mirrored here. The wait is counted in calendar days
/// (`State::calendar_epoch`), the one clock two ledgers share, **from the
/// later of the send's day and the day its number entered the window**
/// (`entered_day`): a send that waited outside the window behind a flood gets
/// a window of its own, in which its recipient may still mirror it. A send
/// that provably cannot be mirrored or forwarded is refused at once, and so
/// is **a send the partner marked lost**: its sender's ledger has given it up
/// and refunds it to nobody, so no signature in the wait could make it a
/// mirror. **No record outlives the number's place in the window**: it is
/// marked refused (`Corridor.refused`) until the watermark passes it
/// (`advance`), since a refused send costs the partner's members nothing and a
/// record each would be a stock nobody here pays for; a number below the
/// watermark with no record reads as refused. A page refusing nothing is
/// refused: `ET-COR-006` where some covered number still waits, `ET-COR-003`
/// where none is a number to refuse.
pub(crate) fn refuse(state: &mut State, partner: &str, evidence: &Evidence) -> Res<()> {
    let corridor = trusted_corridor(state, partner)?;
    let (from, limit) = page_path_of(&state.chain_id, evidence)?;
    let page = partner_page(state, partner, corridor, evidence)?;
    let today = state.calendar_epoch(state.epoch);
    let due = due_on_page(state, partner, corridor, &page, from, limit, today)?;
    let corridor = state.corridors.get_mut(&partner.to_string()).ok_or(Error(ET_COR_NOT_OPEN))?;
    for n in due {
        corridor.refused.insert(n);
    }
    advance(corridor, today);
    Ok(())
}

/// **The numbers of the window not yet handled that `page` names and whose
/// refusal is due** (`refusal_due`), on calendar day `today`, or the refusal
/// a page naming none takes: `ET-COR-006` where some covered number still
/// waits, `ET-COR-003` where none is a number to refuse, `ET-COR-005` for a
/// page naming a number twice. What `refuse` applies, and what the ingress
/// screens a refusal by before a token (`screen_crank`).
#[allow(clippy::too_many_arguments)]
pub(super) fn due_on_page(
    state: &State,
    partner: &str,
    corridor: &Corridor,
    page: &SendsPage,
    from: u64,
    limit: u64,
    today: u64,
) -> Res<Vec<u64>> {
    let mut due = Vec::new();
    let mut waits = false;
    let mut seen = std::collections::BTreeSet::new();
    for row in &page.sends {
        // A line names each number once: a page that does not is no page a
        // ledger served (`ET-COR-005`).
        if !seen.insert(row.n) {
            return Err(Error(ET_COR_CLAIM));
        }
        if row.n < from || row.n - from >= limit || !unhandled(corridor, row.n) {
            continue;
        }
        match refusal_due(state, partner, corridor, row, today) {
            Some(true) => due.push(row.n),
            Some(false) => waits = true,
            None => {}
        }
    }
    if due.is_empty() {
        return Err(Error(if waits { ET_COR_WAIT } else { ET_COR_ORDER }));
    }
    Ok(due)
}

/// `Tx::CorridorSettle`: how the partner handled a page of our numbers
/// (`MirrorsPage`). Every send in flight the page names mirrored is closed;
/// every one it names refused is refunded, the row paying the sender back
/// what it was paid, in this ledger's own unit; a hub's forward settled
/// resolves the number it carried (`close_send`). A page naming nothing in
/// flight that the partner handled is refused (`ET-COR-003`); a send
/// already lost (`sweep_lost`, `enact_close`) is in flight no more and
/// settled by nothing.
pub(crate) fn settle(state: &mut State, partner: &str, evidence: &Evidence) -> Res<()> {
    let corridor = state.corridors.get(partner).ok_or(Error(ET_COR_NOT_OPEN))?;
    in_trust(state, corridor)?;
    let (from, limit) = mirrors_page_path_of(&state.chain_id, evidence)?;
    let (body, _) = verify_evidence(partner, &corridor.partner_set, &evidence.path, evidence)?;
    let claim = Error(ET_COR_CLAIM);
    let page: MirrorsPage = serde_json::from_slice(body).map_err(|_| claim)?;
    if page.chain_id != partner
        || page.partner != state.chain_id
        || page.from != from
        || page.protocol != crate::codec::PROTOCOL_VERSION
    {
        return Err(claim);
    }
    let row = corridor.row;
    let mut handled: Vec<(u64, ContractId, bool)> = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for r in &page.rows {
        // A record names each number once: a page naming one twice is no
        // page a ledger served, and would settle it twice (`ET-COR-005`).
        if !seen.insert(r.n) {
            return Err(claim);
        }
        if r.n < from || r.n - from >= limit {
            continue;
        }
        let Some(&contract) = corridor.in_flight.get(&r.n) else { continue };
        match r.status {
            WireMirrorStatus::Pending => {}
            WireMirrorStatus::Mirrored => handled.push((r.n, contract, true)),
            WireMirrorStatus::Refused => handled.push((r.n, contract, false)),
        }
    }
    if handled.is_empty() {
        return Err(Error(ET_COR_ORDER));
    }
    for (n, contract, mirrored) in handled {
        if mirrored {
            close_send(state, partner, n, contract, SendStatus::Mirrored)?;
        } else {
            let (sender, amount) = {
                let c = state.contracts.get(&contract).ok_or(Error(ET_COR_ORDER))?;
                (c.debtor, c.send.as_ref().map_or(0, |s| s.amount_minor))
            };
            refund(state, row, sender, amount)?;
            close_send(state, partner, n, contract, SendStatus::Refunded)?;
        }
    }
    Ok(())
}

/// The corridor row pays `sender` back: netting, the row's balance, the
/// row's cover, an IOU for the rest, staking nobody. A sender that has exited
/// is credited nothing (`sale::credit`): what the row holds of the amount goes
/// to the reserve, as for any exit.
fn refund(state: &mut State, row: MemberId, sender: MemberId, amount_minor: u64) -> Res<()> {
    // A send a re-denomination floored to nothing owes nothing back.
    if amount_minor == 0 {
        return Ok(());
    }
    if member(state, sender)?.status == MemberStatus::Exited {
        let held = member(state, row)?.pos.min(amount_minor);
        let parts = crate::sale::spend_newest(state, row, held)?;
        let spent: u64 = parts.iter().map(|&(_, a)| a).sum();
        state.recovered = state.recovered.saturating_add(spent);
        return Ok(());
    }
    purchase(
        state,
        Spec {
            seller: Party::Member(sender),
            buyer: Party::Member(row),
            amount: Some(amount_minor),
            maturity_epochs: state.params.min_maturity_epochs,
            arb: None,
            pays_a_debt: false,
            mode: Mode::Refund,
            offline: None,
            not_after: 0,
        },
        &[],
        None,
    )
    .map(|_| ())
}

/// `Tx::CorridorSetUpdate`: the partner's set read again, at a later partner
/// height (`height_min`), from its own `/network/validators`, on the evidence
/// of more than two thirds of the set recorded. **The set it reads is the one
/// recorded or a changed one.** The same set confirms the record: it moves
/// the height and the epoch the set was recorded (`Corridor.recorded_epoch`),
/// which renews its trusting period, and nothing else. **A changed set is
/// vouched for by its own validators too**: the recorded validators who
/// attested it, counted at the power the NEW set gives them, hold more than a
/// third of it, so a set that keeps nothing of the one recorded is followed
/// by the two-thirds repointing and by nothing a handful of keys the record
/// still names can sign (`ET-COR-010`). A closed corridor takes none, and a
/// record past its trusting period takes one all the same: reading the set
/// again is what renews it.
pub(crate) fn set_update(state: &mut State, partner: &str, evidence: &Evidence) -> Res<()> {
    let corridor = open_corridor(state, partner)?;
    if height_min(evidence).is_some_and(|h| h <= corridor.partner_height) {
        return Err(Error(ET_COR_SET));
    }
    let (body, height) =
        verify_evidence_at(partner, &corridor.partner_set, VALIDATORS_PATH, evidence, Quorum::TwoThirds)?;
    let set = set_of_body(partner, body)?;
    if set != corridor.partner_set && !vouched_by_attesters(&set, evidence) {
        return Err(Error(ET_COR_SET));
    }
    let epoch = state.epoch;
    let corridor = state.corridors.get_mut(&partner.to_string()).ok_or(Error(ET_COR_NOT_OPEN))?;
    corridor.partner_set = set;
    corridor.partner_height = height;
    corridor.recorded_epoch = epoch;
    Ok(())
}

/// `Tx::CorridorPartnerUnit`: the partner's unit followed to the `v_base` its
/// own `/corridor/unit` served at a partner height past the one the unit was
/// read at (`height_min`), on the evidence of more than two thirds of the set
/// recorded: it reprices every mirror, so it is counted as a new set is.
/// **It changes the unit**, and the rate with it (`rerated`): the partner
/// re-denominating by π multiplies its `v_base` by π, so our units per its
/// unit divide by π and a mirror pays the same in real terms. A step is a
/// re-denomination's: its factor lies inside the band (`unit_step_holds`).
/// Anything else, a unit under one minor unit or the one recorded, a step
/// outside the band, or a rate it would leave at nothing or past a `u64`, is
/// refused (`ET-COR-013`) and nothing changes, so the second call is refused
/// too: the height and the unit it would have to move past are the ones it
/// wrote.
pub(crate) fn partner_unit(state: &mut State, partner: &str, evidence: &Evidence) -> Res<()> {
    let corridor = trusted_corridor(state, partner)?;
    let stale = Error(ET_COR_UNIT);
    if height_min(evidence).is_some_and(|h| h <= corridor.unit_height) {
        return Err(stale);
    }
    let (body, height) = verify_evidence_at(partner, &corridor.partner_set, UNIT_PATH, evidence, Quorum::TwoThirds)?;
    let claim = Error(ET_COR_CLAIM);
    let body: UnitBody = serde_json::from_slice(body).map_err(|_| claim)?;
    if body.chain_id != partner {
        return Err(claim);
    }
    if body.v_base_minor == 0 || body.v_base_minor == corridor.partner_unit {
        return Err(stale);
    }
    if !unit_step_holds(corridor.partner_unit, body.v_base_minor) {
        return Err(stale);
    }
    let rate = rerated(corridor.rate_ppb, corridor.partner_unit, body.v_base_minor).ok_or(stale)?;
    let corridor = state.corridors.get_mut(&partner.to_string()).ok_or(Error(ET_COR_NOT_OPEN))?;
    corridor.rate_ppb = rate;
    corridor.partner_unit = body.v_base_minor;
    corridor.unit_height = height;
    Ok(())
}

/// A validator set as the registry holds it: sorted by key, the validators
/// with no power left out, no key twice, something to count. `None` for one
/// that is empty, powerless, too long, or names a key twice.
pub(super) fn normalised(mut set: Vec<(Key, u64)>) -> Option<Vec<(Key, u64)>> {
    set.retain(|&(_, power)| power > 0);
    set.sort_by_key(|&(key, _)| key);
    if set.is_empty() || set.len() > MAX_PARTNER_SET || set.windows(2).any(|w| w[0].0 == w[1].0) {
        return None;
    }
    Some(set)
}

/// The rate a repointing to a unit of `partner_unit` leaves: the rate in force
/// where the unit is the one recorded, else divided as a `CorridorPartnerUnit`
/// would divide it. `None` for a unit under one minor unit, or a rate that
/// would be nothing or past a `u64`.
pub(super) fn repointed_rate(corridor: &Corridor, partner_unit: u64) -> Option<u64> {
    match partner_unit {
        0 => None,
        same if same == corridor.partner_unit => Some(corridor.rate_ppb),
        moved => rerated(corridor.rate_ppb, corridor.partner_unit, moved),
    }
}
