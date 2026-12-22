//! The per-row invariants: each member and contract row agrees with the
//! tallies, balances, legs and stakes kept beside it.

use crate::params::Params;
use crate::state::State;
use crate::types::{Member, MemberId, MemberStatus, Owed, ParamKey};

use super::aggregates::live;
use super::Violation;

/// **A member's own tallies, each asked of the row alone.** Three facts that
/// no other clause compares with anything, none a bound on a live dial:
///
/// - **A signature is never from the future** (`Member.last_signed_epoch`):
///   it is stamped with the epoch the ledger stands at, which only rises.
/// - **Every bond is still held** (`Member.bonds`, keyed by release epoch):
///   the boundary hands back each bond at or before the epoch it closes
///   (`State::release_bonds`) and a charge is keyed past the epoch it is made
///   in, so a bond due and kept would be a fee; and the encumbrance sums in a
///   `u64`, which `Member::bond_enc` adds. Neither bounds a bond's SIZE, which
///   follows the bond unit it was charged at and a re-denomination.
/// - **A relief is kept for somebody the holder listed, or who has left**
///   (`Member.relieved`): the run-down writes only into the listing
///   (`sale::lapse_to_beneficiaries`) and the holder's next signature takes
///   what it kept, so an entry names a member of the listing. A beneficiary's
///   exit takes it out of the listing and not out of what the holder had
///   earned on it, which waits for that signature; so does a row retired
///   since.
pub(super) fn tallies_row(state: &State, id: MemberId, m: &Member) -> Result<(), String> {
    let epoch = state.epoch;
    if m.last_signed_epoch > epoch {
        return Err(format!(
            "member {id}: last signed at epoch {}, past the epoch {epoch} the ledger stands at",
            m.last_signed_epoch
        ));
    }
    if let Some((&due, _)) = m.bonds.first_key_value() {
        if due <= epoch {
            return Err(format!(
                "member {id}: a bond due at epoch {due}, not after the epoch {epoch} the ledger stands at"
            ));
        }
    }
    let encumbered: u128 = m.bonds.values().map(|&a| a as u128).sum();
    if encumbered > u64::MAX as u128 {
        return Err(format!("member {id}: an encumbrance of {encumbered}, which no u64 holds"));
    }
    for b in m.relieved.keys() {
        if !m.beneficiaries.contains_key(b)
            && state.members.get(b).is_some_and(|row| row.status != MemberStatus::Exited)
        {
            return Err(format!("member {id}: relief kept for member {b}, whom its listing does not name"));
        }
    }
    Ok(())
}

/// **A claim owes no more than it was booked at, and an award is a closed
/// panel's.** `outstanding` only falls from `original` (a payment, a netting,
/// a re-denomination that floors both), and every row that is written new, a
/// piece or a leg included, is written with the two equal. A covered row a
/// re-denomination re-reads off its floored hold and IOU part can owe a unit
/// more than the whole floored to, and is booked at what it owes then
/// (`State::rescale`). `arb_award` is written once, with `arb_awarded`
/// (`apply::arb_award`), so a figure beside an unclosed panel was written by
/// nothing. An award is at most its terms' ceiling and amount: it is minted
/// as the least of the median and the two, and a re-denomination floors all
/// three by one factor, which keeps the order.
pub(super) fn amounts_row(c: &crate::types::Contract) -> Result<(), Violation> {
    if c.outstanding > c.original {
        return Err(Violation(format!("contract {}: {} owed of {} booked", c.id, c.outstanding, c.original)));
    }
    if c.arb_award != 0 && !c.arb_awarded {
        return Err(Violation(format!(
            "contract {}: an award of {} recorded where no panel closed",
            c.id, c.arb_award
        )));
    }
    let bound = c.arb.as_ref().map_or(0, |t| t.award_cap.min(t.amount));
    if c.arb_award > bound {
        return Err(Violation(format!(
            "contract {}: an award of {} above the {bound} its terms bound it to",
            c.id, c.arb_award
        )));
    }
    Ok(())
}

/// **A member's sales tally is keyed by a term the ledger has reached**
/// (`Member.sold`): a sale counts in the term its epoch falls in, the term is
/// genesis data and the epoch only rises, so a key ahead of today's term is a
/// tally no sale wrote. Nothing else about it is asked: no rule reads it.
pub(super) fn sold_row(state: &State, id: MemberId, m: &Member) -> Result<(), String> {
    let now = state.term_of(state.epoch);
    if m.sold.term > now {
        return Err(format!("member {id}: a sales tally kept for term {}, past the term {now} of today", m.sold.term));
    }
    Ok(())
}

/// One member's balance, on its own: its dated parts sum to it, one per epoch
/// they are stamped and the one stamped first first, none empty, no more than
/// one per epoch of the longest window a vote can set and one more, and it
/// sits beside no debt. A part may outlive its stamp — negative debt nobody
/// directs keeps its value — and the parts past it are merged into one at every
/// credit (`sale::credit`), which is what the length bound reads. The bound is
/// genesis data and a constant, never the live window: a part's stamp was
/// written under the window of its day, and a vote since moves nothing it holds.
/// An exited row holds none at all.
pub(super) fn balance_row(state: &State, id: MemberId, m: &Member) -> Result<(), String> {
    let parts: u128 = m.pos_parts.iter().map(|&(_, a)| a as u128).sum();
    if parts != m.pos as u128 {
        return Err(format!("member {id}: dated parts sum to {parts} against a balance of {}", m.pos));
    }
    if m.pos_parts.iter().any(|&(_, a)| a == 0) {
        return Err(format!("member {id}: a balance part is empty"));
    }
    if !m.pos_parts.windows(2).all(|w| w[0].0 < w[1].0) {
        return Err(format!("member {id}: balance parts are not one per epoch, the one stamped first first"));
    }
    let longest = (Params::safe_range(ParamKey::FadeTerms).1 as u64).saturating_mul(state.params.min_maturity_epochs);
    if m.pos_parts.len() as u64 > longest.saturating_add(1) {
        return Err(format!(
            "member {id}: {} balance parts, past the {} one per epoch of the longest window and one more allow",
            m.pos_parts.len(),
            longest.saturating_add(1)
        ));
    }
    if m.pos > 0 && m.debt_out > 0 {
        return Err(format!("member {id} holds {} beside a debt of {}", m.pos, m.debt_out));
    }
    // An exited row holds no negative debt: `Exit` asks an active member for
    // none and sweeps a suspended one's into the reserve, and what would reach
    // the row afterwards goes to the reserve (`sale::credit`).
    if m.status == MemberStatus::Exited && m.pos > 0 {
        return Err(format!("member {id} has exited and holds {}", m.pos));
    }
    Ok(())
}

/// **A seed member's leg pairs, on its own row**: each names a distinct leg
/// and a distinct piece, both rows on the book, the leg this member's own debt
/// — to the community, or back to the levy once the levy has lent it — and
/// the piece a claim this member holds on somebody else. That is what bounds
/// what new cover adds back (`State::leg_overlap`): a sum over distinct legs
/// of this member's own is at most what it owes, so a seed net of it never
/// exceeds the declaration; and it is what a payment of the piece reads to
/// find the leg it pays first (`sale::leg_of`). A row's parties stay put while
/// the pair stands, and whom a leg is owed to moves only from the community to
/// the levy (`sale::levy_legs`), both admitted here, so the row that wrote the
/// pair is the one that can break it. Whether both rows are still LIVE is not
/// asked: a pair stands until the boundary after its leg is paid
/// (`apply::drop_settled_legs`), its piece kept on the book while it does
/// (`apply::prune_closed_rows`), and every reader of a pair reads only its
/// live rows.
pub(super) fn legs_row(state: &State, id: MemberId, m: &Member) -> Result<(), String> {
    let mut legs = std::collections::BTreeSet::new();
    let mut pieces = std::collections::BTreeSet::new();
    for &(leg, piece) in &m.legs {
        if !legs.insert(leg) {
            return Err(format!("member {id}: leg {leg} is paired twice"));
        }
        if !pieces.insert(piece) {
            return Err(format!("member {id}: piece {piece} is paired twice"));
        }
        match state.contracts.get(&leg) {
            Some(c) if c.debtor == id && c.creditor == id && matches!(c.owed, Owed::Community | Owed::Levy) => {}
            Some(_) => return Err(format!("member {id}: leg {leg} is not its own debt to the community or the levy")),
            None => return Err(format!("member {id}: leg {leg} is paired and not on the book")),
        }
        match state.contracts.get(&piece) {
            Some(c) if c.creditor == id && c.debtor != id && c.owed == Owed::Creditor => {}
            Some(_) => return Err(format!("member {id}: piece {piece} is not a claim it holds")),
            None => return Err(format!("member {id}: piece {piece} is paired and not on the book")),
        }
    }
    Ok(())
}

/// **A window stands before its row's first purchase, on a member**
/// (`Seat.stood`): the member standing behind it is on the ledger, is not the
/// row itself and is no corridor row, and neither is the row, since only an
/// ordinary purchase two parties signed opens one; and the row has bought
/// nothing, since the first purchase that books spends the window
/// (`sale::spend_stood`), an award its loser buys back among them, so a row
/// holding one is the debtor of no purchase on the book. `bought` is the
/// latter, read by the caller. Whether the window's end has passed is not
/// asked: the boundary closes it (`apply::sweep_cranks`), and nothing reads
/// one past its end.
pub(super) fn stood_row(state: &State, id: MemberId, m: &Member, bought: bool) -> Result<(), String> {
    let Some(stood) = m.seat.as_ref().and_then(|s| s.stood) else { return Ok(()) };
    if m.corridor.is_some() {
        return Err(format!("member {id} is a corridor row and has its first purchase stood behind"));
    }
    match state.members.get(&stood.by) {
        Some(by) if stood.by != id && by.corridor.is_none() => {}
        Some(_) => return Err(format!("member {id}'s first purchase is stood behind by {}", stood.by)),
        None => {
            return Err(format!("member {id}'s first purchase is stood behind by {}, who is not a member", stood.by))
        }
    }
    if bought {
        return Err(format!("member {id} has bought and its first purchase is still stood behind"));
    }
    Ok(())
}

/// **A member's count is one its offline purchases could have recorded, and
/// an epoch of suspension stands beside a suspension** (`Member.count`,
/// `Member.suspended_at`): every recorded stretch claims something, starts at
/// or above the settled floor and past the end of the one before it, ends at
/// or below `sale::count::MAX_COUNT`, and names a pass read at or before the
/// epoch the ledger stands at; a corridor row, which buys nothing offline,
/// records none. An epoch of suspension is kept only on a suspended member,
/// and is not from the future. Not the converse: a member suspended before
/// the ledger kept the epoch has none.
pub(super) fn count_row(state: &State, id: MemberId, m: &Member) -> Result<(), String> {
    let count = &m.count;
    if count.settled > crate::sale::count::MAX_COUNT {
        return Err(format!("member {id}: a count settled at {}, past the highest a count reaches", count.settled));
    }
    if m.corridor.is_some() && (count.settled > 0 || !count.stretches.is_empty()) {
        return Err(format!("member {id} is a corridor row and records a count"));
    }
    let mut floor = count.settled;
    for (&lo, r) in &count.stretches {
        if lo < floor || r.hi <= lo || r.hi > crate::sale::count::MAX_COUNT {
            return Err(format!(
                "member {id}: a recorded stretch ({lo}, {}] below the floor {floor}, empty, or past the highest a count \
                 reaches",
                r.hi
            ));
        }
        if r.pass_epoch > state.epoch {
            return Err(format!(
                "member {id}: a stretch recorded under a pass read at epoch {}, past the epoch {} the ledger stands at",
                r.pass_epoch, state.epoch
            ));
        }
        floor = r.hi;
    }
    if let Some(at) = m.suspended_at {
        if m.status != MemberStatus::Suspended {
            return Err(format!("member {id}: an epoch of suspension kept on a member that is not suspended"));
        }
        if at > state.epoch {
            return Err(format!(
                "member {id}: suspended at epoch {at}, past the epoch {} the ledger stands at",
                state.epoch
            ));
        }
    }
    Ok(())
}

/// **A pending exit stands on a row that can leave, and falls due no later
/// than a request made now would** (`Member.exit_at`, `apply::exit`): never
/// on a member that has left, whose exit cleared it, nor on a corridor row,
/// which no `Exit` reaches; and at most `sale::count::EXIT_DELAY_EPOCHS` past
/// the epoch the ledger stands at, a kernel bound.
pub(super) fn exit_row(state: &State, id: MemberId, m: &Member) -> Result<(), String> {
    let Some(at) = m.exit_at else { return Ok(()) };
    if m.status == MemberStatus::Exited || m.corridor.is_some() {
        return Err(format!("member {id}: an exit pending on a member that has left or a corridor row"));
    }
    if at > state.epoch.saturating_add(crate::sale::count::EXIT_DELAY_EPOCHS) {
        return Err(format!(
            "member {id}: an exit due at epoch {at}, later than a request at epoch {} would fall due",
            state.epoch
        ));
    }
    Ok(())
}

/// **A row found empty was found so within the wait, and a last rotation
/// retired keys the row still holds** (`Member.empty_since`,
/// `Member.last_rotation`): a mark is never from the future, never on a
/// corridor row, which is never retired, and never older than
/// `sale::count::EXIT_DELAY_EPOCHS`, since the sweep that finds a marked row
/// still empty that long after retires it and one that finds it otherwise
/// clears the mark. A last rotation was asked for no later than the epoch the
/// ledger stands at, on a row that is not a corridor's, which no rotation
/// reaches, and every key it names is one the row retired, so the buyer's
/// side it signs is the account's.
pub(super) fn wait_row(state: &State, id: MemberId, m: &Member) -> Result<(), String> {
    if let Some(at) = m.empty_since {
        if m.corridor.is_some()
            || at > state.epoch
            || state.epoch >= at.saturating_add(crate::sale::count::EXIT_DELAY_EPOCHS)
        {
            return Err(format!(
                "member {id}: found empty at epoch {at}, on a corridor row, past the epoch {} the ledger stands at, or \
                 a whole exit delay before it",
                state.epoch
            ));
        }
    }
    if let Some(r) = &m.last_rotation {
        if m.corridor.is_some() || r.opened_epoch > state.epoch || r.retired.iter().any(|k| !m.retired_keys.contains(k))
        {
            return Err(format!(
                "member {id}: a last rotation asked for at epoch {}, on a corridor row, past the epoch {} the ledger \
                 stands at, or naming a key the row did not retire",
                r.opened_epoch, state.epoch
            ));
        }
    }
    Ok(())
}

/// **Whether `id` is the debtor of a purchase on the book**, off the book's
/// index: `None` while the index is stale, and the reader walks the book.
pub(super) fn bought_by_index(state: &State, id: MemberId) -> Option<bool> {
    let mut rows = state.contracts.rows_of(id)?;
    Some(rows.any(|cid| {
        state
            .contracts
            .get(&cid)
            .is_some_and(|c| c.debtor == id && c.owed == Owed::Purchase)
    }))
}

/// **A guarantee stands behind a live cover**: a row naming the member that
/// invited its debtor (`sale::guarantee`) is a live, covered purchase, or one
/// carried (`Contract::carried`), whose cover and guarantee the carry keeps,
/// never the debtor's own, naming a row that is there, since the sweep retires
/// no row a guarantee names (`apply::retire_empty_rows`). The loss landing on
/// the inviter, the cover paid or dropped, and the row closing each clear it.
pub(super) fn guarantee_row(state: &State, c: &crate::types::Contract) -> Result<(), Violation> {
    let Some(g) = c.guarantor else { return Ok(()) };
    if g == c.debtor {
        return Err(Violation(format!("contract {} names its own debtor {} as guarantor", c.id, g)));
    }
    if c.owed != Owed::Purchase && !c.carried() {
        return Err(Violation(format!(
            "contract {} names guarantor {} and is neither a purchase nor carried",
            c.id, g
        )));
    }
    if !(live(c) && c.covered) {
        return Err(Violation(format!("contract {} names guarantor {} and is not a live covered row", c.id, g)));
    }
    if !state.members.contains_key(&g) {
        return Err(Violation(format!("contract {} names guarantor {}, whose row is gone", c.id, g)));
    }
    Ok(())
}

/// **A carried row is one the carry wrote** (`sale::carry`): a row active,
/// covered and owed whole to its creditor is a covered purchase a holder's
/// negative debt paid the community for, so none of it is at its creditor's
/// own risk (what the seller lent past the cover stayed on the row it came
/// from), neither party is a corridor row, and it falls due within a term of
/// today: written a term out and moved by nothing after (`apply::extend`
/// refuses it). The term is genesis data and the epoch only rises, so a row
/// that held when it was written holds until it is written again.
pub(super) fn carried_row(state: &State, c: &crate::types::Contract) -> Result<(), Violation> {
    if !c.carried() {
        return Ok(());
    }
    if c.uncovered != 0 {
        return Err(Violation(format!("carried contract {} leaves {} to its creditor's own risk", c.id, c.uncovered)));
    }
    if let Some(p) = [c.debtor, c.creditor]
        .into_iter()
        .find(|p| state.members.get(p).is_some_and(|m| m.corridor.is_some()))
    {
        return Err(Violation(format!("carried contract {} names corridor row {p}", c.id)));
    }
    let latest = state.epoch.saturating_add(state.params.min_maturity_epochs);
    if c.maturity_epoch > latest {
        return Err(Violation(format!(
            "carried contract {} falls due at epoch {}, past the term ending at {latest}",
            c.id, c.maturity_epoch
        )));
    }
    Ok(())
}

/// **Invariant 7, both sides of a drawn seat**: every seat `m.drawn` records
/// is a live row whose seat is held on `m` and drawn for that seller, and a
/// seat `m` holds as drawn is recorded under its seller. What bounds a
/// seller's draws on one buyer is this map, so a record naming a seat that is
/// not there would refuse a draw nothing holds, and a record missing would let
/// a second one in.
pub(super) fn drawn_names_its_seats(state: &State, m: &Member) -> Result<(), String> {
    for (&seller, &row) in &m.drawn {
        match state.members.get(&row).and_then(|r| r.seat.as_ref()) {
            Some(seat) if seat.sponsor == m.id && seat.drawn_for == Some(seller) => {}
            _ => {
                return Err(format!(
                    "invariant 7: member {} records a seat drawn for {seller} on row {row}, which it does not carry",
                    m.id
                ))
            }
        }
    }
    drawn_is_recorded(state, m)
}

/// The row's side: a seat drawn for a seller is in its sponsor's record.
pub(super) fn drawn_is_recorded(state: &State, row: &Member) -> Result<(), String> {
    let Some(seat) = &row.seat else { return Ok(()) };
    let Some(seller) = seat.drawn_for else { return Ok(()) };
    match state.members.get(&seat.sponsor) {
        Some(b) if b.drawn.get(&seller) == Some(&row.id) => Ok(()),
        _ => Err(format!(
            "invariant 7: row {}'s seat was drawn on {} for {seller}, and {} does not record it",
            row.id, seat.sponsor, seat.sponsor
        )),
    }
}
