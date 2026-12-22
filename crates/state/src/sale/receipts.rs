//! Receipts: the negative-debt parts a payment spends, what a receipt pays
//! down, and the stakes written for it.

use std::collections::VecDeque;

use crate::apply::{member_mut, rehold_public};
use crate::errors::*;
use crate::state::State;
use crate::types::*;

use super::in_kind_part;

/// Negative debt in flight: `(gone, amount)` parts, the one gone first first.
pub(crate) type Parts = Vec<(u64, u64)>;

/// Take `amount` off the front — the negative debt gone first — of `parts`.
pub(super) fn cut(parts: &mut Parts, amount: u64) -> Parts {
    let mut out = Parts::new();
    let mut left = amount;
    while left > 0 {
        let Some((at, a)) = parts.first_mut() else { break };
        let take = left.min(*a);
        out.push((*at, take));
        *a -= take;
        left -= take;
        if *a == 0 {
            parts.remove(0);
        }
    }
    out
}

pub(super) fn total(parts: &Parts) -> u64 {
    parts.iter().map(|&(_, a)| a).sum()
}

/// Spend `amount` of `m`'s balance, the negative debt gone LAST first: what a
/// buyer pays with, so the part stamped first stays with whoever has kept it
/// longest. Returned gone first first, the order every other reader takes
/// parts in.
pub(crate) fn spend_newest(state: &mut State, m: MemberId, amount: u64) -> Res<Parts> {
    let mm = member_mut(state, m)?;
    if amount > mm.pos {
        return Err(Error(ET_CTR_BAD_AMOUNT));
    }
    mm.pos -= amount;
    mm.pos_parts.reverse();
    let mut out = cut(&mut mm.pos_parts, amount);
    mm.pos_parts.reverse();
    out.reverse();
    Ok(out)
}

/// Spend `amount` of `m`'s balance, the negative debt gone FIRST first: what a
/// seed member pays its share of a default with, and what a holder gives up to
/// the levy (`levy_legs`).
pub(crate) fn spend_oldest(state: &mut State, m: MemberId, amount: u64) -> Res<Parts> {
    let mm = member_mut(state, m)?;
    if amount > mm.pos {
        return Err(Error(ET_CTR_BAD_AMOUNT));
    }
    mm.pos -= amount;
    Ok(cut(&mut mm.pos_parts, amount))
}

/// Credit `parts` to `m`'s balance, each keeping the epoch stamped on it: the
/// date travels with the negative debt, so passing it on renews nothing.
///
/// **Parts past their stamp are one part**, stamped at the earliest of them.
/// Past its stamp a part's stamp orders nothing: a listing offers such a part
/// whole, and the levy and the carry read only whether a part is past its
/// stamp (`carry::parked`), which the merged part still is, so merging moves
/// no unit in any of them and a payment received costs its receiver nothing.
/// It is what bounds the list, since negative debt nobody directs keeps its
/// value: after a credit, one part per epoch of the longest window ahead, and
/// this one (`invariants::balance_row`).
///
/// **An exited row is credited nothing**: it can neither spend negative debt
/// nor be levied, so a unit parked there is a unit of community debt owed to
/// nobody who is here, for ever. Every path that would reach one sends the
/// parts to the reserve first (`receive`, `pay_unstaked`), and this refusal is
/// what makes a path nobody thought of fail where it is written.
fn credit(state: &mut State, m: MemberId, parts: Parts) -> Res<()> {
    let epoch = state.epoch;
    let mm = member_mut(state, m)?;
    if mm.status == MemberStatus::Exited && parts.iter().any(|&(_, a)| a > 0) {
        return Err(Error(ET_MEM_NOT_ACTIVE));
    }
    for (at, a) in parts {
        if a == 0 {
            continue;
        }
        mm.pos += a;
        let i = mm.pos_parts.partition_point(|&(t, _)| t <= at);
        if i > 0 && mm.pos_parts[i - 1].0 == at {
            mm.pos_parts[i - 1].1 += a;
        } else {
            mm.pos_parts.insert(i, (at, a));
        }
    }
    let past = mm.pos_parts.partition_point(|&(t, _)| t <= epoch);
    if past > 1 {
        let first = mm.pos_parts[0].0;
        let held: u64 = mm.pos_parts.drain(..past).map(|(_, a)| a).sum();
        mm.pos_parts.insert(0, (first, held));
    }
    Ok(())
}

/// Whether `m` is a row that has exited, which is credited nothing (`credit`).
pub(super) fn exited(state: &State, m: MemberId) -> bool {
    state.members.get(&m).is_some_and(|x| x.status == MemberStatus::Exited)
}

/// A stake a receipt earned, written once every hold of the transition has
/// settled: `(payer, debtor, amount paid down)`.
pub(super) type Earned = Vec<(MemberId, MemberId, u64)>;

/// What `m` owes, in the order a receipt pays it: the row due EARLIEST first,
/// the id breaking a tie. A defaulted row is past its date, so it comes before
/// every live one.
pub(super) fn obligations(state: &State, m: MemberId) -> Vec<ContractId> {
    let live = |c: &Contract| {
        c.debtor == m && c.outstanding > 0 && matches!(c.status, ContractStatus::Active | ContractStatus::Expired)
    };
    let mut rows: Vec<(u64, ContractId)> = owed_by(state, m)
        .filter(|c| live(c))
        .map(|c| (c.maturity_epoch, c.id))
        .collect();
    rows.sort_unstable();
    rows.into_iter().map(|(_, id)| id).collect()
}

/// The rows `m` is the debtor of, closed ones included while they are kept:
/// through the book's index while it is fresh, and off the whole book, which
/// answers the same, while it is not (`journal::Book`).
pub(super) fn owed_by(state: &State, m: MemberId) -> Box<dyn Iterator<Item = &Contract> + '_> {
    match state.contracts.rows_of(m) {
        Some(ids) => Box::new(ids.filter_map(move |id| state.contracts.get(&id).map(|c| &**c))),
        None => Box::new(state.contracts.values().map(|c| &**c).filter(move |c| c.debtor == m)),
    }
}

/// How much of `m`'s draw on the POOL a receipt of `amount` would give back,
/// once the sale the receipt belongs to has netted `netted` of the creditor's
/// parts in kind, which it does before anything is received (`netting`): a
/// row it pays whole is closed and not walked, and one it pays in part is
/// walked for what is left, so the receipt reaches the rows behind it sooner.
///
/// **A row gives back what its hold stops covering** (`apply::rehold`): a live
/// row keeps its covered part, a closed one nothing. A purchase's covered part
/// is what it owes the community, so paying the community gives back; paying
/// its IOU does not. A carried piece (`Contract::carried`) is owed whole to its
/// holder and still draws, so paying its holder gives back too, by a receipt
/// or by the netting.
pub(super) fn pooled_part(state: &State, m: MemberId, amount: u64, netted: &[(ContractId, u64)]) -> u64 {
    let dust = state.params.dust_minor();
    // What `close_if_paid` closes a row at, and what a row's draw keeps once
    // it is paid.
    let closed = |c: &Contract| c.outstanding == 0 || (c.community_part() == 0 && c.outstanding <= dust);
    let keeps = |c: &Contract, drew: u64| if closed(c) { 0 } else { c.covered_part().min(drew) };
    // Looked up by row, once per reading: a seller with many rows netted would
    // otherwise be walked once per row it owes.
    let netted: std::collections::BTreeMap<ContractId, u64> = netted.iter().copied().collect();
    let mut pooled = 0;
    for (&cid, &take) in &netted {
        let Some(c) = state.contracts.get(&cid).filter(|c| c.debtor == m && c.pooled > 0) else { continue };
        let mut after = c.clone();
        after.pay_creditor(take);
        pooled += c.pooled - keeps(&after, c.pooled);
    }
    let mut left = amount;
    for cid in obligations(state, m) {
        if left == 0 {
            break;
        }
        let c = &state.contracts[&cid];
        let mut row = c.clone();
        if let Some(&take) = netted.get(&cid) {
            row.pay_creditor(take);
            if closed(&row) {
                continue;
            }
        }
        let drew = keeps(&row, c.pooled);
        let community = left.min(row.community_part());
        left -= community;
        let creditor = left.min(row.creditor_part());
        left -= creditor;
        if drew > 0 {
            row.pay_down(community);
            row.pay_creditor(creditor);
            pooled += drew - keeps(&row, drew);
        }
    }
    pooled
}

/// Close a row that owes nothing more, or at most dust to its creditor alone:
/// the community's part is never forgiven, because a unit of it is a unit of
/// somebody's balance.
pub(super) fn close_if_paid(state: &mut State, cid: ContractId, before: u64) -> Res<u64> {
    let dust = state.params.dust_minor();
    let cm = state.contracts.get_mut(&cid).ok_or(Error(ET_CTR_UNKNOWN))?;
    let expired = cm.status == ContractStatus::Expired;
    if cm.outstanding == 0 || (cm.community_part() == 0 && cm.outstanding <= dust) {
        cm.status = if expired { ContractStatus::Cured } else { ContractStatus::Settled };
        cm.outstanding = 0;
        cm.uncovered = 0;
        cm.lent = 0;
        // A guarantee stands behind a live cover, and a closed row has none.
        cm.guarantor = None;
    }
    let cleared = before - cm.outstanding;
    let debtor = cm.debtor;
    let d = member_mut(state, debtor)?;
    d.debt_out = d.debt_out.saturating_sub(cleared);
    if expired {
        d.rep.open_default = d.rep.open_default.saturating_sub(cleared);
    }
    Ok(cleared)
}

/// A payment in flight to `to`, and the rows it has gone through WHOLE since it
/// last split or shrank: each paid by all of it, to that row's creditor. A
/// payment that comes back to one of those rows has gone round a ring of IOUs
/// (`receive`).
///
/// `leg` is the leg the payment pays FIRST at `to`: a payment of a piece is
/// the defaulter paying the loss its creditor stepped into, and the piece and
/// its leg are one loss (`Member.legs`), so what the piece is paid pays the
/// leg it answers before any other debt of its holder (`leg_of`).
pub(super) struct Packet {
    to: MemberId,
    parts: Parts,
    trail: Trail,
    leg: Option<ContractId>,
}

/// The leg `piece` answers, where its creditor keeps the pair: what a payment
/// of the piece pays first at the creditor (`Packet::leg`). Read only while
/// the piece is a claim its creditor holds; `receive` pays the leg only while
/// it is a live debt of the creditor's own.
fn leg_of(state: &State, piece: &Contract) -> Option<ContractId> {
    if piece.owed != Owed::Creditor {
        return None;
    }
    state
        .members
        .get(&piece.creditor)?
        .legs
        .iter()
        .find(|&&(_, p)| p == piece.id)
        .map(|&(leg, _)| leg)
}

/// The rows a payment has gone through whole, in order, and where each sits.
#[derive(Default)]
pub(super) struct Trail {
    pub(super) rows: Vec<ContractId>,
    pub(super) at: std::collections::BTreeMap<ContractId, usize>,
}

/// **`m` receives `parts` of balance**, and pays what it owes before it holds
/// anything.
///
/// Walks `m`'s rows earliest due first. On each, the community's part is paid
/// first — the negative debt is destroyed with the debt it was the other face of, and
/// the hold follows the debt down (`apply::rehold`) — then the creditor's
/// part, whose negative debt goes on to the creditor through `queue`, where it pays
/// what THEY owe in turn. What is left is `m`'s balance, each part keeping the
/// epoch it is gone.
///
/// **What a piece is paid pays its leg first.** A payment that reaches `m`
/// through a subrogated piece `m` holds carries the leg `m` owes beside it
/// (`leg`), and that leg is walked before every other row: the piece and the
/// leg are one loss, so the defaulter paying the piece makes the community
/// whole through it — or, once the levy has lent the leg, the holders it took
/// from — whatever else `m` owes and whenever it falls due. Walked earliest
/// due first instead, a seed member owing anybody anything due before its leg
/// would pass the defaulter's cure to that creditor, its seed arc freed by the
/// cure while the leg fell to the holders.
///
/// **A leg pays what the levy lent first, into the reserve**
/// (`State::recovered`), and never to a creditor: it names its own debtor, and
/// what it is paid waits there for the boundary's hand-back (`hand_back`);
/// then what the levy has not lent yet, to the community. Expired, it leads every live row of its debtor's, so a
/// seed member's receipts pay the levy back before anything is held. **A creditor part owed to an exited member is paid into
/// the reserve** (`State::recovered`): an IOU its holder left behind is still
/// paid down by its debtor's receipts, and what it is paid is nobody's
/// (`credit`).
///
/// **A ring is gone round in one step.** A payment that pays one row whole
/// keeps its trail; one that meets a row already on its trail has gone once
/// round a ring of IOUs, and would go round again for every unit of it until
/// the smallest row gave out — a trip count the amounts choose. So the laps
/// every row of the ring can take are taken at once: as many as leave each row
/// above dust, which is exactly what the walk would do lap by lap, and the
/// next lap then splits or closes a row and the ring is gone. Only a
/// payment's whole value can go round unchanged; one that splits closes a row
/// and one absorbed by the community shrinks, so each walk ends. **A lap is a
/// netting in kind**, each row paid by the same unit again, so no row takes
/// more of the laps than it may be paid in kind (`in_kind_part`): a piece
/// whose leg stands is lapped only above it, and a payment of the piece then
/// goes to the leg, which absorbs it.
///
/// `payer` is whose balance this was; it stakes `m` for what the receipt paid
/// down, collected into `earned` and written by the caller once every hold has
/// settled. `None` pays down without staking: an IOU payment reaching its
/// holder, whose debtor signed nothing here; a lapse; an award.
#[allow(clippy::too_many_arguments)]
pub(super) fn receive(
    state: &mut State,
    m: MemberId,
    mut parts: Parts,
    payer: Option<MemberId>,
    mut trail: Trail,
    leg: Option<ContractId>,
    queue: &mut VecDeque<Packet>,
    earned: &mut Earned,
) -> Res<()> {
    #[cfg(test)]
    super::SEARCHES.with(|c| c.borrow_mut().receipts += 1);
    let mut left = total(&parts);
    let mut rows = obligations(state, m);
    if let Some(i) = leg.and_then(|l| rows.iter().position(|&r| r == l)) {
        let first = rows.remove(i);
        rows.insert(0, first);
    }
    // Whole: all of it to the creditor of the row due first.
    let whole = |state: &State| {
        rows.first().copied().filter(|cid| {
            let c = &state.contracts[cid];
            left > 0 && c.community_part() == 0 && c.creditor_part() >= left
        })
    };
    if let Some(&j) = whole(state).and_then(|cid| trail.at.get(&cid)) {
        let dust = state.params.dust_minor();
        let laps = trail.rows[j..]
            .iter()
            .map(|cid| {
                let c = &state.contracts[cid];
                c.creditor_part().saturating_sub(dust + 1).min(in_kind_part(state, c)) / left
            })
            .min()
            .unwrap_or(0);
        if laps > 0 {
            let each = laps * left;
            for &cid in &trail.rows[j..] {
                let before = state.contracts.get(&cid).ok_or(Error(ET_CTR_UNKNOWN))?.outstanding;
                let debtor = {
                    let c = state.contracts.get_mut(&cid).ok_or(Error(ET_CTR_UNKNOWN))?;
                    c.pay_creditor(each);
                    c.debtor
                };
                close_if_paid(state, cid, before)?;
                rehold_public(state, cid)?;
                let rep = &mut member_mut(state, debtor)?.rep;
                rep.d_out_minor = rep.d_out_minor.saturating_add(each);
            }
        }
        trail = Trail::default();
    }
    let whole = whole(state);
    let mut paid_down: u64 = 0;
    for cid in rows {
        if left == 0 {
            break;
        }
        let c = state.contracts.get(&cid).ok_or(Error(ET_CTR_UNKNOWN))?.clone();
        // **A leg pays back what the levy lent first**: a row naming its own
        // debtor owes its creditor part to the holders the levy took from,
        // and what it is paid waits in the reserve for the boundary's
        // hand-back; it goes round no ring, since it names no creditor to pass
        // to. Then what the levy has not lent, to the community.
        let leg = c.debtor == c.creditor;
        let lent_back = if leg { left.min(c.creditor_part()) } else { 0 };
        if lent_back > 0 {
            let paid = cut(&mut parts, lent_back);
            state
                .contracts
                .get_mut(&cid)
                .ok_or(Error(ET_CTR_UNKNOWN))?
                .pay_creditor(lent_back);
            left -= lent_back;
            state.recovered = state.recovered.saturating_add(total(&paid));
        }
        let to_community = left.min(c.community_part());
        if to_community > 0 {
            cut(&mut parts, to_community);
            state
                .contracts
                .get_mut(&cid)
                .ok_or(Error(ET_CTR_UNKNOWN))?
                .pay_down(to_community);
            left -= to_community;
        }
        let to_creditor = if leg { 0 } else { left.min(c.creditor_part()) };
        if to_creditor > 0 {
            let paid = cut(&mut parts, to_creditor);
            state
                .contracts
                .get_mut(&cid)
                .ok_or(Error(ET_CTR_UNKNOWN))?
                .pay_creditor(to_creditor);
            left -= to_creditor;
            if exited(state, c.creditor) {
                // **What would reach an exited row is nobody's.** A member may
                // leave while it is still owed an IOU; what its debtor pays on
                // it goes to the reserve, as a forfeited tally does, and never
                // to a row that can neither spend it nor be levied.
                state.recovered = state.recovered.saturating_add(total(&paid));
            } else {
                let trail = match whole {
                    Some(w) if w == cid => {
                        let mut t = std::mem::take(&mut trail);
                        t.at.insert(cid, t.rows.len());
                        t.rows.push(cid);
                        t
                    }
                    _ => Trail::default(),
                };
                let leg = leg_of(state, &c);
                queue.push_back(Packet { to: c.creditor, parts: paid, trail, leg });
            }
        }
        close_if_paid(state, cid, c.outstanding)?;
        rehold_public(state, cid)?;
        let taken = lent_back + to_community + to_creditor;
        let rep = &mut member_mut(state, m)?.rep;
        rep.d_out_minor = rep.d_out_minor.saturating_add(taken);
        paid_down += taken;
    }
    if let Some(p) = payer {
        if p != m && paid_down > 0 {
            earned.push((p, m, paid_down));
        }
    }
    credit(state, m, parts)
}

/// Pay what the queue carries: each IOU payment reaching its holder, who pays
/// down what they owe in turn and stakes nobody, since its debtor signed
/// nothing here. Ends because a payment either splits, closing a row, shrinks
/// into a debt to the community or a balance, or goes round a ring, which
/// `receive` takes whole.
pub(super) fn drain(state: &mut State, mut queue: VecDeque<Packet>, earned: &mut Earned) -> Res<()> {
    while let Some(p) = queue.pop_front() {
        receive(state, p.to, p.parts, None, p.trail, p.leg, &mut queue, earned)?;
    }
    Ok(())
}

/// Write the stakes a transition's payments earned, each capped by what its
/// payer may confer on the residual the whole transition left, read once per
/// payer up to the largest amount it stakes (`Conferrable`).
///
/// **One payment stakes once.** What one payer paid down for one debtor in one
/// transition is summed before it is staked — a creditor buying back from its
/// debtor nets the IOU part and pays the covered part from its balance in the
/// same act, and staking the two apart would read the peak of the halves
/// rather than the payment. Across transitions the edge takes the peak, as it
/// always has, so a loop of small payments raises nothing.
pub(super) fn write_stakes(state: &mut State, earned: Earned) -> Res<()> {
    let mut by_pair: std::collections::BTreeMap<(MemberId, MemberId), u64> = Default::default();
    for (payer, debtor, amount) in earned {
        let slot = by_pair.entry((payer, debtor)).or_insert(0);
        *slot = slot.saturating_add(amount);
    }
    let mut confer = crate::apply::Conferrable::default();
    for (&(payer, _), &amount) in &by_pair {
        confer.expect(payer, amount);
    }
    for ((payer, debtor), amount) in by_pair {
        confer.stake(state, debtor, payer, amount);
    }
    Ok(())
}
