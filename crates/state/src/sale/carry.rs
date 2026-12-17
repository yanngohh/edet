//! **The carry: a covered debt that falls due unpaid is carried one more term
//! by negative debt parked past its stamp.**
//!
//! A member that sells and never buys ends up holding the medium, and nothing
//! bounds how much: the covered debts that are its other face then fall due
//! with nothing circulating to pay them, and default onto the seed members and
//! the inviters who stood behind them. So at the boundary, before the sweep
//! marks it, the covered part of a purchase falling due unpaid is paid to the
//! community by the members holding negative debt past its stamp (`parked`),
//! the largest holding first, and each takes the community's place as creditor
//! of the piece it paid, for one more term.
//!
//! **What moves is whom the debt is owed to, and nothing else.** A holder's
//! parts stamped first pay its piece (`spend_oldest`), destroying that much
//! negative debt with that much debt to the community, so conservation holds by
//! the move itself. The hold is divided by route among the pieces and what no
//! holder reached (`split_hold`), so each still holds exactly what it covers
//! and the cover stands where it stood: the debtor's standing stays consumed,
//! so a member that never pays draws no cover by being carried, and the seed
//! members or the inviter still stand behind every piece, the guarantee named
//! on each. A piece is not in default. Nobody signs, so nobody is staked, as
//! nobody is by the levy.
//!
//! **The largest holdings first, each as far as it reaches.** Holders are taken
//! by what they hold parked, the lowest id among equals; each carries as much
//! of what is left as its parked holding reaches, short of leaving a rest at or
//! below dust, and the walk ends at the first piece that would be at or below
//! dust. So no piece and no rest is dust, and every piece but a row's last
//! takes its holder's whole reach: one boundary writes at most two pieces a row
//! falling due beyond one per holder it empties. Never the debtor, never a row
//! that has left (it holds nothing), and never a corridor row on either side: a
//! partner's row holds no claim a member owes, and a corridor row's debts are
//! settled by the vote that closes it, at the next boundary
//! (`corridor::enact_close`), which a carry would put off a term.
//!
//! **The row keeps what is not carried.** What no holder reached stays on the
//! row, owed to the community with its slice of the hold, and what the seller
//! lent past the cover stays there too, the seller's claim, due when it was,
//! with its panel: the sweep marks the row as it always has. A row left with
//! nothing of either becomes the first holder's piece, keeping its id and its
//! history; every other piece is a row of its own. The debtor owes what it
//! owed, in several rows.
//!
//! **Carried once.** A carried piece falling due unpaid goes back to the
//! community before the sweep reaches it: owed as a purchase again, and its
//! holder credited what it is still owed, stamped today, so it is parked again
//! (`pay_unstaked`, its own debts first; an exited holder's share goes to the
//! reserve). Then the sweep marks it as any default: substitution onto the seed
//! members or the guarantor, the legs, the levy. The carry runs before the
//! hand-back in one boundary, so a piece handed back is marked by the same
//! sweep and is never carried again. While carried, the debtor's receipts pay
//! its pieces as any claim owed to its creditor is paid, earliest due first,
//! the hold following them down; a piece is not extended (`apply::extend`),
//! since the seed stands behind its date. A piece whose hold a downward
//! re-denomination floors to nothing moves into the uncovered tier as any
//! obligation under one minor unit does (`State::rescale`): its holder's IOU,
//! not carried and not handed back.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use edet_kernel::flow;

use crate::apply::horizon;
use crate::errors::*;
use crate::state::State;
use crate::types::*;

use super::pay_unstaked;
use super::receipts::spend_oldest;

/// **What of `m`'s negative debt is parked**: its parts stamped at or before
/// `epoch`, capped at what it holds. What the levy's second tier lends
/// (`levy_order`) and what carries a debt falling due (`carry`).
pub(super) fn parked(m: &Member, epoch: u64) -> u64 {
    m.pos_parts
        .iter()
        .filter(|&&(stamp, _)| stamp <= epoch)
        .fold(0u64, |s, &(_, a)| s.saturating_add(a))
        .min(m.pos)
}

/// Whether `id` is a corridor row (`Member.corridor`).
fn corridor_row(state: &State, id: MemberId) -> bool {
    state.members.get(&id).is_some_and(|m| m.corridor.is_some())
}

/// **Carry what falls due today, then hand back what was carried and falls
/// due again** (module note). Run by the boundary after the lapse and before
/// the sweep marks anything, gated as the lapse and the levy are
/// (`Params::lapse`). Each row's pieces and the division of its hold are read
/// before the first write, so a refusal moves nothing.
pub(crate) fn carry(state: &mut State) -> Res<()> {
    if !state.params.lapse {
        return Ok(());
    }
    carry_due(state)?;
    hand_back_carried(state)
}

/// **Who carries what of `need`**: the holders in the order `holders` keeps
/// them, the debtor passed over, each taking as much of what is left as its
/// parked holding reaches, less whatever would leave a rest at or below
/// `dust`; the walk ends at the first take at or below `dust`, since every
/// holder after it holds no more. Returns the takes, in order, each beside the
/// holder's reach, and the rest.
pub(super) fn takes(
    holders: &BTreeSet<(Reverse<u64>, MemberId)>,
    debtor: MemberId,
    need: u64,
    dust: u64,
) -> (Vec<(MemberId, u64, u64)>, u64) {
    let mut out = Vec::new();
    let mut left = need;
    for &(Reverse(reach), id) in holders {
        if left == 0 {
            break;
        }
        if id == debtor {
            continue;
        }
        let mut take = reach.min(left);
        if left - take > 0 && left - take <= dust {
            take = left.saturating_sub(dust.saturating_add(1));
        }
        if take <= dust {
            break;
        }
        out.push((id, take, reach));
        left -= take;
    }
    (out, left)
}

/// **A covered row's hold divided among `amounts`, in order, and `rest`**,
/// each part exactly what it covers, or `None` where the hold does not divide.
///
/// **By route, so every part is still a flow**, as a default divides one
/// (`loss::substitute`): the hold is taken apart into its seed-to-debtor routes
/// in seed member order (`flow::decompose`), and each part takes the next
/// stretch of them, a route cut at any value where a part ends, the rest
/// taking the last; a circulation goes whole to the first part. A pooled draw
/// is divided the same way over its sources (`Contract.sources`), each part
/// drawing exactly what it covers on the pool. Either way the parts sum back to
/// the row's hold arc for arc and seed for seed, which is asked before anything
/// is returned, and the parts with the seed members they reach number at most
/// the parts and the seed members less one, so a default of every part writes
/// no more substitutions than that.
pub(super) fn split_hold(c: &Contract, amounts: &[u64], rest: u64) -> Option<(Vec<Taken>, Taken)> {
    let total = amounts.iter().fold(rest, |s, &a| s.saturating_add(a));
    let wants: Vec<u64> = amounts.iter().copied().chain([rest]).collect();
    if c.pooled > 0 {
        if c.pooled != total || !c.held.edges.is_empty() || !c.held.seed.is_empty() {
            return None;
        }
        let mut sources = c.sources.iter().copied();
        let mut current = sources.next();
        let mut parts: Vec<Taken> = Vec::with_capacity(wants.len());
        for &want in &wants {
            let mut mine: Vec<(usize, u64)> = Vec::new();
            let mut left = want;
            while left > 0 {
                let (u, a) = current?;
                let take = a.min(left);
                mine.push((u, take));
                left -= take;
                current = (a > take).then_some((u, a - take)).or_else(|| sources.next());
            }
            parts.push(if want == 0 { Taken::nothing() } else { Taken::Pooled(want, mine) });
        }
        if current.is_some() {
            return None;
        }
        let rest = parts.pop()?;
        return Some((parts, rest));
    }
    if c.held.amount() != total {
        return None;
    }
    let d = flow::decompose(&c.held, c.debtor as usize).ok()?;
    let mut paths = d.paths.into_iter();
    let mut current = paths.next();
    let mut parts: Vec<Taken> = Vec::with_capacity(wants.len());
    for (i, &want) in wants.iter().enumerate() {
        let mut mine: Vec<flow::Path> = Vec::new();
        let mut left = want;
        while left > 0 {
            let p = current.take()?;
            let take = p.value.min(left);
            mine.push(flow::Path { source: p.source, arcs: p.arcs.clone(), value: take });
            left -= take;
            current = if p.value > take { Some(flow::Path { value: p.value - take, ..p }) } else { paths.next() };
        }
        let rings: &[flow::Cycle] = if i == 0 { &d.cycles } else { &[] };
        let held = flow::from_parts(&mine, rings);
        parts.push(if want == 0 { Taken::nothing() } else { Taken::Fixed(held) });
    }
    if current.is_some() {
        return None;
    }
    // Exact or nothing: the parts sum back to the hold arc for arc.
    let mut edges: BTreeMap<(usize, usize), u64> = BTreeMap::new();
    let mut seed: BTreeMap<usize, u64> = BTreeMap::new();
    for part in &parts {
        if let Taken::Fixed(h) = part {
            for &(k, a) in &h.edges {
                *edges.entry(k).or_insert(0) += a;
            }
            for &(u, a) in &h.seed {
                *seed.entry(u).or_insert(0) += a;
            }
        }
    }
    let mut want_edges: BTreeMap<(usize, usize), u64> = BTreeMap::new();
    for &(k, a) in &c.held.edges {
        *want_edges.entry(k).or_insert(0) += a;
    }
    want_edges.retain(|_, a| *a > 0);
    let want_seed: BTreeMap<usize, u64> = c.held.seed.iter().copied().filter(|&(_, a)| a > 0).collect();
    if edges != want_edges || seed != want_seed {
        return None;
    }
    let rest = parts.pop()?;
    Some((parts, rest))
}

/// The covered purchases falling due unpaid today, in (maturity, id) order,
/// each carried in pieces by the largest parked holdings, as far as they reach.
fn carry_due(state: &mut State) -> Res<()> {
    let epoch = state.epoch;
    let dust = state.params.dust_minor();
    let mut due: Vec<(u64, ContractId)> = state
        .contracts
        .values()
        .filter(|c| c.status == ContractStatus::Active && c.owed == Owed::Purchase)
        .filter(|c| epoch > c.maturity_epoch && c.outstanding > dust && c.community_part() > dust)
        .filter(|c| !corridor_row(state, c.debtor))
        .map(|c| (c.maturity_epoch, c.id))
        .collect();
    if due.is_empty() {
        return Ok(());
    }
    due.sort_unstable();
    // The holders, largest parked first, the lowest id first among equals.
    let mut holders: BTreeSet<(Reverse<u64>, MemberId)> = state
        .members
        .values()
        .filter(|m| m.status != MemberStatus::Exited && m.corridor.is_none())
        .filter_map(|m| {
            let p = parked(m, epoch);
            (p > dust).then_some((Reverse(p), m.id))
        })
        .collect();
    let maturity_epoch = horizon(epoch, state.params.min_maturity_epochs);
    for (_, cid) in due {
        if holders.is_empty() {
            break;
        }
        let c = state.contracts.get(&cid).ok_or(Error(ET_CTR_UNKNOWN))?.clone();
        let (takes, rest) = takes(&holders, c.debtor, c.community_part(), dust);
        if takes.is_empty() {
            continue;
        }
        let amounts: Vec<u64> = takes.iter().map(|&(_, a, _)| a).collect();
        // A hold that does not divide exactly is carried by nobody, and the
        // row is marked as it always was.
        let Some((pieces, kept)) = split_hold(&c, &amounts, rest) else { continue };
        for &(holder, take, had) in &takes {
            spend_oldest(state, holder, take)?;
            holders.remove(&(Reverse(had), holder));
            if had - take > dust {
                holders.insert((Reverse(had - take), holder));
            }
        }
        let piece = |id: ContractId, holder: MemberId, amount: u64, taken: Taken| {
            let mut row = Contract {
                id,
                debtor: c.debtor,
                creditor: holder,
                outstanding: amount,
                original: amount,
                maturity_epoch,
                status: ContractStatus::Active,
                created_epoch: c.created_epoch,
                accepted_epoch: c.accepted_epoch,
                owed: Owed::Creditor,
                covered: true,
                uncovered: 0,
                held: Default::default(),
                pooled: 0,
                sources: Vec::new(),
                arb: None,
                arb_attestations: Default::default(),
                arb_awarded: false,
                arb_award: 0,
                guarantor: c.guarantor,
                lent: 0,
                send: None,
            };
            row.hold(taken);
            row
        };
        let mut pieces = takes.iter().map(|&(holder, amount, _)| (holder, amount)).zip(pieces);
        let cm = state.contracts.get_mut(&cid).ok_or(Error(ET_CTR_UNKNOWN))?;
        if rest > 0 {
            // What nobody reached, beside what the seller lent past the cover:
            // still a purchase, marked by the sweep today.
            cm.outstanding = rest + c.uncovered;
            cm.original = cm.outstanding;
            cm.hold(kept);
        } else if c.uncovered > 0 {
            cm.outstanding = c.uncovered;
            cm.original = c.uncovered;
            cm.hold(Taken::nothing());
            cm.covered = false;
            cm.owed = Owed::Creditor;
            cm.guarantor = None;
        } else if let Some(((holder, amount), taken)) = pieces.next() {
            // Nothing left on the row: it is the first holder's piece, its id
            // and its history kept.
            *cm = Contract { arb: c.arb.clone(), send: c.send.clone(), ..piece(cid, holder, amount, taken) };
            cm.arb_attestations = c.arb_attestations.clone();
            cm.arb_awarded = c.arb_awarded;
            cm.arb_award = c.arb_award;
        }
        for ((holder, amount), taken) in pieces {
            let id = state.next_contract;
            state.next_contract += 1;
            state.contracts.insert(id, piece(id, holder, amount, taken));
        }
        // `debt_out` and the debtor's counters stay: it owes what it owed,
        // in several rows.
    }
    Ok(())
}

/// The carried pieces falling due unpaid, in (maturity, id) order: each owed
/// to the community again and its holder credited what it is owed, stamped
/// today, before the sweep marks it.
fn hand_back_carried(state: &mut State) -> Res<()> {
    let epoch = state.epoch;
    let dust = state.params.dust_minor();
    let mut due: Vec<(u64, ContractId)> = state
        .contracts
        .values()
        .filter(|c| c.carried() && epoch > c.maturity_epoch && c.outstanding > dust)
        .map(|c| (c.maturity_epoch, c.id))
        .collect();
    due.sort_unstable();
    for (_, cid) in due {
        // A hand-back before this one may have paid it on the way.
        let Some(c) = state.contracts.get(&cid).filter(|c| c.carried() && c.outstanding > dust) else {
            continue;
        };
        let (holder, owed) = (c.creditor, c.outstanding);
        state.contracts.get_mut(&cid).ok_or(Error(ET_CTR_UNKNOWN))?.owed = Owed::Purchase;
        pay_unstaked(state, holder, vec![(epoch, owed)])?;
    }
    Ok(())
}
