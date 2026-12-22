//! The per-epoch cranks: windows that close, legs that drop, rows that are
//! pruned or retired, and the wait on a silent proposal.

use std::collections::{BTreeMap, BTreeSet};

use edet_kernel::constants as k;

use crate::state::State;
use crate::types::*;

use super::contracts::{arb_award, mark_expired};
use super::forfeit_bonds;
use super::governance::{enact, enactment_holds, silence_wait_epochs, standing, Standing};
use super::helpers::{horizon, member_mut};
use super::membership::guaranteeing;
use super::rings::net_rings;

/// Run the permissionless cranks over everything that has fallen due, once
/// per epoch boundary, from inside the epoch machinery itself.
///
/// **Nobody runs a permissionless crank.** `MarkExpired` and `ForfeitBonds`
/// are signerless by design, so no party is responsible for calling them, and
/// a default left to whoever submitted one would be unrecorded — the debt
/// would stand, the sanction never land and the creditor never get their
/// remedy. Worse than a gap, it would be a *discretion*: whoever noticed a
/// default first would choose whether and when it counted.
///
/// Running it here rather than from a node's daemon is what removes that
/// discretion entirely. Every validator executes the same block stream over
/// the same state, so the sweep is a function of the ledger — it cannot be
/// forged against a member who is not due, cannot be suppressed by a proposer
/// declining to include a transaction, and cannot be timed.
///
/// **The two transitions stay in the alphabet, and a submitted one finds the
/// work done.** The alphabet is appended to, so the variants stay and anybody
/// may still submit one; but the epoch a default first falls due in, and the
/// epoch a member's exhaustion first reaches the threshold in, are the epochs
/// this sweep ran in, so by the time a block's transactions run the work is
/// done and a submitted crank is refused (`ET_CTR_BAD_STATE`,
/// `ET_BOND_NOT_FORFEITABLE`). The one way a `ForfeitBonds` is accepted is a
/// member whose count completed while it held no more than dust (the sweep
/// skips it and the count stays) and who has placed a bond since: that bond is
/// taken by hand, and the next boundary would take it anyway.
///
/// Both cranks are already idempotent and already pure state checks, which is
/// what makes them safe to run this way: `mark_expired` refuses anything not
/// Active and past maturity, `forfeit_bonds` refuses anything not in sustained
/// exhaustion, and each resets the condition it fires on. Their errors are
/// dropped rather than propagated — this runs inside `begin_block`, which is
/// infallible by design, and "this contract was not due after all" is the
/// expected outcome for most of what a sweep looks at.
///
/// Cost is one pass over the contract book per epoch boundary, ordered by
/// contract id (a `BTreeMap`), which is negligible beside the flow queries the
/// same block already runs. A maturity index would make it proportional to
/// what is DUE rather than to what exists, and is the right change when the
/// book outgrows the scan; it is not one yet.
pub(crate) fn sweep_cranks(state: &mut State, from: u64) {
    // **What a holder directs runs down into its beneficiaries' debts** — before
    // the sweep marks them, so the relief reaches them in time.
    let _ = crate::sale::lapse(state, from);
    // **A covered debt falling due unpaid is carried one more term by
    // negative debt parked past its stamp**, and one carried falling due
    // again goes back to the community (`sale::carry`): after the lapse,
    // whose relief may pay it first, and before the sweep, which marks what
    // the carry left.
    let _ = crate::sale::carry(state);
    let due: Vec<ContractId> = state
        .contracts
        .values()
        .filter(|c| c.status == ContractStatus::Active)
        .filter(|c| state.epoch > c.maturity_epoch && c.outstanding > state.params.dust_minor())
        .map(|c| c.id)
        .collect();
    for id in due {
        let _ = mark_expired(state, id);
    }
    // **Rings of defaults, netted by their minimum.** After `mark_expired`,
    // because every hop has to be in default; before the forfeitures, because
    // netting lowers `open_default` and a member the ring relieved should not
    // be sanctioned on a figure the same sweep is about to correct.
    let _ = net_rings(state);
    let saturated: Vec<MemberId> = state
        .members
        .values()
        .filter(|m| m.bond_saturated_epochs >= state.params.bond_forfeit_epochs)
        .filter(|m| m.bond_enc() > state.params.dust_minor())
        .map(|m| m.id)
        .collect();
    for id in saturated {
        let _ = forfeit_bonds(state, id);
    }
    // Arbitration windows that have closed. Every attestation the window
    // received is in the median, so this is the only place an award is minted
    // — see `arb_award`.
    let closed: Vec<ContractId> = state
        .contracts
        .values()
        .filter(|c| !c.arb_awarded)
        .filter(|c| {
            c.arb
                .as_ref()
                .is_some_and(|a| state.epoch > horizon(c.created_epoch, a.window_epochs))
        })
        .map(|c| c.id)
        .collect();
    for id in closed {
        let _ = arb_award(state, id);
    }
    // **What seed members paid back goes back to whom the levy took from**,
    // and then **held negative debt lends to the legs that fell due**: the
    // hand-back first, so what nobody is owed is lent before anybody's
    // negative debt is taken. After the awards, so a loser's own negative debt
    // pays its award before the levy reaches it; before `drop_settled_legs`,
    // so a leg paid by today's hand-back forgets its pair today.
    let _ = crate::sale::hand_back(state);
    let _ = crate::sale::levy_legs(state, from);
    // **An act carried only by silence waits three terms** (`wait_on_silence`):
    // after the levy, because a slice lent today can carry a leg past its
    // franchise terms and move the live seed both bars read, so the pass reads
    // the roll this boundary leaves; before `drop_settled_legs`, because an
    // enactment here can re-denominate and floor a leg to nothing, whose pair
    // must be forgotten before `prune_closed_rows` drops the row; before
    // `prune_closed_rows`, which keeps a proposal whose wait has not ended and
    // must see the wait this pass starts or clears; and before
    // `retire_empty_rows`, since an enactment can seat a seed member or a
    // validator, which names its row.
    wait_on_silence(state);
    drop_settled_legs(state);
    // A closed corridor whose row stayed because it owed: out the day it owes
    // nothing. After the defaults above, which are what clear its debts. And a
    // send nobody settled in a retention of calendar days is lost to its
    // sender; before the pruning, which counts its retention from today.
    crate::corridor::sweep_closed(state);
    crate::corridor::sweep_lost(state);
    prune_closed_rows(state);
    // Before the rows are retired, so a window that has passed names its
    // member no longer.
    close_lapsed_windows(state);
    retire_empty_rows(state);
}

/// **A window nobody spent closes with its term** (`Seat.stood`): a row seated
/// as a seller whose term has passed without a purchase keeps no member
/// standing behind it, and names it no longer. A pure read of every row,
/// then a write to the rows whose window ended before today.
fn close_lapsed_windows(state: &mut State) {
    let epoch = state.epoch;
    let lapsed: Vec<MemberId> = state
        .members
        .values()
        .filter(|m| m.seat.as_ref().and_then(|s| s.stood).is_some_and(|s| s.until < epoch))
        .map(|m| m.id)
        .collect();
    for id in lapsed {
        crate::sale::spend_stood(state, id);
    }
}

/// Forget the leg pairs that can never count again (`Member.legs`): a pair
/// whose leg is paid and whose piece holds nothing. While the leg still owes —
/// to the community, or back to the levy — the pair stands, even once its
/// piece is paid: a leg owed back to the levy is held to its pair
/// (`invariants::cover_row`), a piece that no longer owes adds nothing back
/// (`State::leg_overlap`) and nets nothing in kind. While the piece still
/// holds, the pair stands too, its leg paid: it is what lifts the hold from
/// the seed (`State::lifted`). Both rows stay on the book while the pair
/// names them (`prune_closed_rows`). Before `prune_closed_rows`, so no pair
/// outlives a row it names.
fn drop_settled_legs(state: &mut State) {
    let live = |state: &State, id: ContractId| {
        state
            .contracts
            .get(&id)
            .is_some_and(|c| c.outstanding > 0 && matches!(c.status, ContractStatus::Active | ContractStatus::Expired))
    };
    let holds = |state: &State, id: ContractId| state.contracts.get(&id).is_some_and(|c| c.held.amount() > 0);
    let ids: Vec<MemberId> = state.members.values().filter(|m| !m.legs.is_empty()).map(|m| m.id).collect();
    for id in ids {
        let legs = &state.members[&id].legs;
        let keep: Vec<(ContractId, ContractId)> = legs
            .iter()
            .copied()
            .filter(|&(leg, piece)| live(state, leg) || (live(state, piece) && holds(state, piece)))
            .collect();
        if keep.len() != legs.len() {
            if let Ok(m) = member_mut(state, id) {
                m.legs = keep;
            }
        }
    }
}

/// Drop the rows that have stopped being able to say anything.
///
/// **A write budget bounds a RATE, and a row is a STOCK.** The allowance
/// refills every epoch, so what it buys over time is unbounded, while every
/// obligation and every proposal it buys is permanent: hashed into the state
/// root on every block, walked by every sweep, served by every view. Without a
/// retirement rule the ledger grows for ever at whatever rate the community
/// trades at, and there is no rate limit that fixes that — a limit bounds the
/// rate and the problem is the integral.
///
/// **Only rows that are CLOSED and past their windows.** An `Expired`
/// obligation is live: it is a default, the audit counts it, and its hold is
/// still reserved (a default releases no flow). A `Settled` or `Cured` one owes
/// nothing, holds nothing, and answers only "this was paid" —
/// which the block history records and the stake the settlement conferred
/// already reflects. Retention runs from creation and never ends before the
/// arbitration window both parties agreed, because that window is the one
/// period in which the row itself is still evidence somebody may act on.
///
/// Ids are never reused (`next_contract`, `next_proposal` only ever rise), so a
/// pruned row cannot be confused with a later one, and an inclusion proof taken
/// while it was live still verifies against the root it was taken against — a
/// leaf salt binds the snapshot it belongs to.
fn prune_closed_rows(state: &mut State) {
    let epoch = state.epoch;
    // A piece paid while its leg still owes, and a leg paid while its piece
    // still holds, are named by the pair until both are done
    // (`drop_settled_legs`), and the audit reads every row a pair names.
    let mut paired: BTreeSet<ContractId> = state
        .members
        .values()
        .flat_map(|m| m.legs.iter().flat_map(|&(leg, piece)| [leg, piece]))
        .collect();
    // The row of a corridor send in flight is the send's record, named by
    // the corridor's index until the send is settled or lost.
    paired.extend(crate::corridor::named_contracts(state));
    state.contracts.retain(|id, c| {
        if matches!(c.status, ContractStatus::Active | ContractStatus::Expired) || paired.contains(id) {
            return true;
        }
        let window = c.arb.as_ref().map(|a| a.window_epochs).unwrap_or(0);
        let keep_until = horizon(c.created_epoch, k::CLOSED_RETENTION_EPOCHS.max(window));
        epoch <= keep_until
    });
    // **A wait outlives the retention, and so does its record**: a proposal
    // that waited on silence is kept `PROPOSAL_RETENTION_EPOCHS` past the end
    // of its wait (`waits_from` plus `silence_wait_epochs`) where that is
    // later than its opening, enacted or not. Kept from the opening alone, an
    // act enacted at the boundary its wait ends at was dropped by the same
    // sweep whenever it had opened a retention before, and a boundary
    // enactment carries no transaction in any block: the row is its only
    // trace. A chain whose three terms outrun the retention keeps a waiting
    // act until it can take effect for the same reason.
    let wait = silence_wait_epochs(state);
    state.proposals.retain(|_, p| {
        let from = p.waits_from.map_or(p.opened_epoch, |w| horizon(w, wait)).max(p.opened_epoch);
        epoch <= horizon(from, k::PROPOSAL_RETENTION_EPOCHS)
    });
    // What a corridor keeps of the sends it settled and the partner's it
    // handled goes on the same schedule as a closed obligation.
    crate::corridor::prune(state);
}

/// Drop the rows that hold nothing, owe nothing and are named by nothing —
/// after `prune_closed_rows`, since a closed obligation names its parties for
/// as long as it is kept.
///
/// **A row is a stock and its seat is the one bond that does not return; an
/// empty row is not a stock.** The conditions are the whole of what a row can
/// hold or be held by. **Read where a row could retire**: the tests a row
/// meets on its own come first, and only where some row passes them are the
/// book, the panels, the proposals, the guardian rolls and the seats read, one
/// pass each, and the graph only at the stakes touching such a row, off the
/// debtor-side index (the whole graph while the index is stale). A boundary
/// where no row is old and empty enough reads nothing more; one where some are
/// never costs the members times the edges. A tally the levy has not repaid (`Member.levied`) is one of them:
/// the row is owed what the seed members pay back (`sale::hand_back`), and a
/// row retired with it would leave the payment in the reserve. Every
/// one of them is something only the member, a counterparty or a ceremony can
/// put there, which is what makes retirement a rule and not a lever:
/// `k::ROW_RETENTION_EPOCHS` says the rest. A suspended row is never retired
/// — a sanction is not nothing.
///
/// **A stake names its two ends only at the establishment floor or above**
/// (`bond::ESTABLISHED_FRACTION` of `v_base`, the test the allowance and the
/// proposal read: something to lose), or while it carries a reservation,
/// whatever its size. Decay is exact at every size, so a stake of 1.00 stands
/// above a minor unit for about 2,300 epochs: read as "any edge", one small
/// trade would hold a row and its seat for six years and the window would
/// never churn. A row whose every stake, in and out, is under the
/// floor and holds nothing is empty, and `retire_row` drops those stakes with
/// it: invariant 3 holds every edge to two members, and a stake that names
/// nobody's standing is what the floor says it is. A reserved arc names its
/// ends because invariant 4 holds the arc to its reservation, so dropping it
/// would halt every node at this sweep.
///
/// **An active row found empty waits as an exit does.** The sweep that first
/// finds it empty marks it (`Member.empty_since`), and no pass is issued to
/// a marked row; it is retired at the first sweep at least
/// `sale::count::EXIT_DELAY_EPOCHS` later that still finds it empty, so a
/// purchase made under a pass read before the mark, with no node answering,
/// finds its buyer and its seller still seated. A row found named
/// or holding something again loses its mark, and its next mark waits again.
/// A row that has left is retired at the first sweep that finds it empty: its
/// exit waited already, and no pass is issued to it.
pub(super) fn retire_empty_rows(state: &mut State) {
    let epoch = state.epoch;
    // **The rows the sweep could retire, read first**: every test a row meets
    // on its own fields and its own place in the ledger's maps, each a pure
    // read, so the order they are asked in changes nothing. Being named is
    // asked last, and only of these: a boundary where no row is old enough
    // and empty enough reads no stake, no obligation and no proposal at all.
    let candidates: Vec<MemberId> = state
        .members
        .values()
        .filter(|m| matches!(m.status, MemberStatus::Active | MemberStatus::Exited))
        .filter(|m| epoch > horizon(m.joined_epoch, k::ROW_RETENTION_EPOCHS))
        // A corridor row is the registry's, whatever it holds.
        .filter(|m| m.corridor.is_none())
        .filter(|m| {
            m.debt_out == 0
                && m.pos == 0
                && m.rep.open_default == 0
                && m.bond_enc() == 0
                && m.pending_rotation.is_none()
                // A tally is what the levy owes the row back: a holder the
                // levy wiped to zero holds nothing and is named by nothing,
                // and the hand-back pays only members it can find.
                && m.levied == 0
                // **A row that rotated keeps the keys it rotated from**, each
                // claimed by it for good: retired, the row would free them
                // for a later seating, and the holder of one — the thief a
                // rotation answers — would take the account's address back.
                && m.retired_keys.is_empty()
        })
        .filter(|m| {
            !state.forfeit_reserve.contains_key(&m.id)
                && !state.seed_members.contains_key(&m.id)
                && !state.validators.contains_key(&m.id)
        })
        .map(|m| m.id)
        .collect();
    let marked: Vec<MemberId> = state
        .members
        .values()
        .filter(|m| m.empty_since.is_some())
        .map(|m| m.id)
        .collect();
    if candidates.is_empty() && marked.is_empty() {
        return;
    }
    let (named, mut faint) =
        if candidates.is_empty() { (BTreeSet::new(), BTreeMap::new()) } else { named_rows(state, &candidates) };
    let empty: BTreeSet<MemberId> = candidates.into_iter().filter(|id| !named.contains(id)).collect();
    // A mark stands only on a row every sweep since has found empty.
    for id in marked {
        if !empty.contains(&id) {
            if let Ok(m) = member_mut(state, id) {
                m.empty_since = None;
            }
        }
    }
    for id in empty {
        let Some(m) = state.members.get(&id) else { continue };
        let due = match (m.status, m.empty_since) {
            (MemberStatus::Exited, _) => true,
            (_, Some(at)) => epoch >= horizon(at, crate::sale::count::EXIT_DELAY_EPOCHS),
            (_, None) => {
                if let Ok(m) = member_mut(state, id) {
                    m.empty_since = Some(epoch);
                }
                false
            }
        };
        if due {
            let stakes = faint.remove(&id).unwrap_or_default();
            retire_row(state, id, &stakes);
        }
    }
}

/// **The candidates something still names**, and the stakes under the floor
/// touching each, which a retired row takes out of the graph with it, in the
/// graph's own order (`retire_empty_rows`).
#[allow(clippy::type_complexity)]
fn named_rows(state: &State, candidates: &[MemberId]) -> (BTreeSet<MemberId>, BTreeMap<MemberId, Vec<(usize, usize)>>) {
    let floor = State::to_minor(state.params.v_base * crate::bond::ESTABLISHED_FRACTION);
    let names =
        |state: &State, key: &(usize, usize), w: u64| w >= floor || state.reserved.get(key).is_some_and(|&r| r > 0);
    let mut named: BTreeSet<MemberId> = BTreeSet::new();
    // The stakes under the floor, by each end they name: what a retired row
    // takes out of the graph with it, in the graph's own order.
    let mut faint: BTreeMap<MemberId, Vec<(usize, usize)>> = BTreeMap::new();
    if state.edges.is_indexed() {
        // **Only the stakes touching a candidate**: its own out of the graph's
        // range, those into it off the debtor-side index, which covers every
        // stake while it is fresh (an entry naming no stake is skipped). A
        // candidate is named by a stake as the whole walk names it, and its
        // faint stakes are the whole walk's, in the same order.
        for &id in candidates {
            let at = id as usize;
            let mut touching: Vec<((usize, usize), u64)> = state
                .edges
                .range((at, 0)..=(at, usize::MAX))
                .map(|(&key, &w)| (key, w))
                .collect();
            for &c in state.edges.backers_of(at) {
                if let Some(&w) = state.edges.get(&(c, at)) {
                    touching.push(((c, at), w));
                }
            }
            touching.sort_unstable();
            touching.dedup();
            for (key, w) in touching {
                if names(state, &key, w) {
                    named.insert(id);
                } else {
                    faint.entry(id).or_default().push(key);
                }
            }
        }
    } else {
        for (&(c, d), &w) in state.edges.iter() {
            if names(state, &(c, d), w) {
                named.insert(c as MemberId);
                named.insert(d as MemberId);
            } else {
                faint.entry(c as MemberId).or_default().push((c, d));
                faint.entry(d as MemberId).or_default().push((c, d));
            }
        }
    }
    for c in state.contracts.values() {
        named.insert(c.debtor);
        named.insert(c.creditor);
        // The member standing behind a newcomer's first purchase, until the
        // row closes or the loss lands on it.
        if let Some(g) = guaranteeing(c) {
            named.insert(g);
        }
        if let Some(a) = &c.arb {
            named.extend(a.arbiters.iter().copied());
            // The parties the panel binds, which a subrogated row's own no
            // longer name: an award is minted between them at the window's
            // close, and a party retired before then would be a claim on a
            // row that is gone.
            named.insert(a.debtor);
            named.insert(a.creditor);
        }
    }
    // A corridor's row is never retired (above), and neither is the sender of a
    // send still in flight, whose refund the row pays.
    named.extend(crate::corridor::named_members(state));
    for p in state.proposals.values() {
        named.insert(p.author);
        named.extend(p.assents.iter().copied());
        match p.kind {
            ProposalKind::Suspend { member }
            | ProposalKind::Unsuspend { member }
            | ProposalKind::ValidatorPower { member, .. } => {
                named.insert(member);
            }
            _ => {}
        }
    }
    for m in state.members.values() {
        if let Some(g) = &m.guardian {
            named.extend(g.guardians.iter().copied());
        }
        // A row that sponsors a live seat is not empty: the seat names its
        // sponsor for the life of the row it bought, and invariant 7 asks that
        // a sponsor be a member. Retiring the sponsor first would orphan the
        // seat and halt every node at this very sweep.
        if let Some(seat) = &m.seat {
            named.insert(seat.sponsor);
            // And the member standing behind the row's first purchase, while
            // the window is open: the audit holds it to a member.
            if let Some(stood) = seat.stood {
                named.insert(stood.by);
            }
        }
    }
    (named, faint)
}

/// Retire one row: unwind its support listings both ways as `exit` does, drop
/// the stakes under the floor that still name it (`stakes`, in and out, none
/// reserved: `State::drop_stakes`), give its seat back to the sponsor's reach,
/// free its keys for a later seating, and drop it. The id is never reused —
/// `next_member` only rises — so a seat another row holds on an arc that names
/// this index stays a valid hold.
pub(super) fn retire_row(state: &mut State, id: MemberId, stakes: &[(usize, usize)]) {
    let Some(m) = state.members.get(&id).cloned() else { return };
    state.drop_stakes(stakes);
    for b in m.beneficiaries.keys() {
        if let Ok(bm) = member_mut(state, *b) {
            bm.supporters_of.remove(&id);
        }
    }
    for l in &m.supporters_of {
        if let Ok(lm) = member_mut(state, *l) {
            lm.beneficiaries.remove(&id);
        }
    }
    if let Some(seat) = &m.seat {
        state.release_seat(&seat.held);
        // A drawn seat goes back to the buyer it was held on, and so does the
        // buyer's room for that seller.
        if let Some(seller) = seat.drawn_for {
            if let Some(b) = state.members.get_mut(&seat.sponsor) {
                b.drawn.remove(&seller);
            }
        }
    }
    for key in m.keys.iter().chain(m.retired_keys.iter()) {
        state.key_index.remove(key);
    }
    state.members.remove(&id);
}

/// **The boundary's pass over the open proposals, in id order**: an act the
/// live roll carries only because seed members fell silent takes effect
/// three terms after it first did, unless one of them signs.
///
/// - Short of the live bar, its wait is cleared: a lapsed member signed, an
///   assenter lapsed, or the roll grew.
/// - Carried on the live bar alone with no wait, its wait starts here: seed
///   members lapsed into an act that the assents of the members still voting
///   carry. An act none of them has assented is never carried on the live bar
///   (`standing`).
/// - Waiting since `silence_wait_epochs` ago or more and still carried on the
///   live bar, it is enacted through the code an assent uses
///   (`enactment_holds`, then `enact`), every guard asked before any write; a
///   guard that refuses leaves it open with its wait standing, and it is
///   tried again at the next boundary.
/// - Carried on both bars with no wait, it waits for an assent, as it always
///   has; with a wait, it keeps it.
///
/// Each proposal is read on the ledger the ones before it left, so an
/// enactment earlier in the pass moves the bars of the ones after it, in an
/// order every replica shares. A boundary with no open proposal reads
/// nothing.
pub(crate) fn wait_on_silence(state: &mut State) {
    let open: Vec<ProposalId> = state.proposals.values().filter(|p| !p.enacted).map(|p| p.id).collect();
    let wait = silence_wait_epochs(state);
    for id in open {
        let Some(p) = state.proposals.get(&id) else { continue };
        let (author, kind, waits_from) = (p.author, p.kind.clone(), p.waits_from);
        let assenting: Vec<MemberId> = p.assents.iter().copied().collect();
        let epoch = state.epoch;
        match (standing(state, author, &kind, &assenting), waits_from) {
            (Standing::Short, Some(_)) => {
                if let Some(p) = state.proposals.get_mut(&id) {
                    p.waits_from = None;
                }
            }
            (Standing::BySilence, None) => {
                if let Some(p) = state.proposals.get_mut(&id) {
                    p.waits_from = Some(epoch);
                }
            }
            // A guard that refuses leaves the wait standing for the next
            // boundary; one that holds is followed by writes that cannot fail.
            (Standing::BySilence | Standing::Carried, Some(from))
                if epoch >= from.saturating_add(wait) && enactment_holds(state, author, &kind).is_ok() =>
            {
                let _ = enact(state, id);
            }
            _ => {}
        }
    }
}
