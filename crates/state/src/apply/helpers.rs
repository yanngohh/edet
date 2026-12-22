//! Helpers the transitions share: lookups, the signed-party checks, and the
//! credit and hold arithmetic.

use crate::errors::*;
use crate::state::State;
use crate::types::*;

// ---------------------------------------------------------------- helpers --

/// What `debtor`'s cached debt would become if they took on `amount` — or a
/// refusal, where the sum is one a `u64` cannot hold.
///
/// **Asked before the first write on every path that mints a claim**, because
/// `dispatch` has no rollback: an overflow discovered after a reservation has
/// been taken or an original discharged is a refusal that has already moved
/// the book. It is the ingress ceiling that makes this unreachable in
/// practice — it takes 8,192 ceiling-sized obligations on one debtor to arrive
/// here, so the amount bound is the fix and this is what keeps the failure a
/// refusal rather than a panic in one build and a silent wrap in the other.
pub(crate) fn debt_after(state: &State, debtor: MemberId, amount: u64) -> Res<u64> {
    member(state, debtor)?
        .debt_out
        .checked_add(amount)
        .ok_or(Error(ET_CTR_BAD_AMOUNT))
}

pub(crate) fn member(state: &State, id: MemberId) -> Res<&Member> {
    state.members.get(&id).map(|m| &**m).ok_or(Error(ET_MEM_UNKNOWN))
}

pub(crate) fn member_mut(state: &mut State, id: MemberId) -> Res<&mut Member> {
    state.members.get_mut(&id).map(|m| &mut **m).ok_or(Error(ET_MEM_UNKNOWN))
}

pub(crate) fn contract(state: &State, id: ContractId) -> Res<Contract> {
    state.contracts.get(&id).map(|c| (**c).clone()).ok_or(Error(ET_CTR_UNKNOWN))
}

pub(crate) fn contract_mut(state: &mut State, id: ContractId) -> Res<&mut Contract> {
    state.contracts.get_mut(&id).ok_or(Error(ET_CTR_UNKNOWN))
}

/// The epoch `delta` epochs after `base`, saturating.
///
/// Every deadline in the state machine is `state.epoch + something`, and each
/// `something` reaches this from a different place — a transaction field, a
/// governed parameter, a guardian config. Saturating here is the structural
/// backstop: the callers that take a value from a transaction bound it against
/// `k::MAX_HORIZON_EPOCHS` first and report a named error, which is the check
/// that carries the meaning; this one exists so that no arithmetic in this
/// file can panic or wrap even if some future caller forgets, or if a value
/// arrives from a genesis file this node did not author. A saturated deadline
/// is `u64::MAX` — unreachable, hence fail-closed for a window that must
/// elapse — never a deadline in the past.
pub(crate) fn horizon(base: u64, delta: u64) -> u64 {
    base.saturating_add(delta)
}

/// Is this key already spoken for — by a member, or by a rotation waiting out
/// its veto window?
///
/// `key_index` alone is not the answer, because `rotate_request` stores the
/// incoming keys in `pending_rotation` (public, replicated state) and does not
/// index them until `rotate_finalize`. A key sitting in that gap could be
/// claimed by an ordinary admission, and the later finalize would then
/// overwrite the index entry — leaving one key in two members' `keys`, one of
/// them unresolvable by `member_of_key` for the rest of its life.
///
/// A registered consensus key is claimed too. `set_consensus_key` refuses a
/// member key; without this half a rotation or a seating could take a
/// validator's consensus key as a member key, and one key was two identities —
/// the separation enforced in one direction only. A lookup, not a walk over
/// every member (`State::key_claimed`).
pub(crate) fn key_is_claimed(state: &State, key: &Key) -> bool {
    state.key_claimed(key)
}

pub(crate) fn require_signed(state: &State, id: MemberId, signers: &[Key]) -> Res<()> {
    if signers.iter().any(|s| member(state, id).map(|m| m.has_key(s)).unwrap_or(false)) {
        Ok(())
    } else {
        member(state, id)?;
        Err(Error(ET_MEM_NOT_SIGNER))
    }
}

/// `require_signed` for the buyer of a purchase, which signs with any key the
/// pass it was made under named when it was made with no node answering
/// (`signer::signs_as_buyer`).
pub(crate) fn require_buyer_signed(
    state: &State,
    id: MemberId,
    signers: &[Key],
    offline: Option<OfflineTerms>,
) -> Res<()> {
    if super::signs_as_buyer(member(state, id)?, signers, offline) {
        Ok(())
    } else {
        Err(Error(ET_MEM_NOT_SIGNER))
    }
}

/// Record a discharge as stake — the ONLY way the stake graph grows.
///
/// ```text
/// stake(c,d) = max(stake(c,d), min(repaid, conferrable(c)))
/// ```
///
/// `repaid` is what THIS obligation has repaid in total — its original less
/// what is still outstanding — and not the installment that arrived. The
/// paper's definition is stated over the obligation's amount when it settles;
/// read per installment instead, a member who honoured 1,000 in two halves
/// held a stake of 500 beside one who paid at once and held 1,000, for the
/// same evidence. The peak over cumulative repayment equals the definition at
/// full settlement and counts installments on the way, and is still a peak
/// under the same cap, so the wash bound is untouched.
///
/// Three properties carry the security and all three are in that one line.
///
/// **Directed.** The edge runs creditor → debtor, so standing is evidence of
/// having OWED and paid. Held symmetrically, extending credit would raise the
/// LENDER's own limit — a member could grow their capacity by lending, which
/// is backwards. It is also why selling earns nothing: 2000 settled sales to
/// twenty well-backed members leave the seller at zero, and one honoured
/// purchase gives them standing at once.
///
/// **A peak, not a sum.** Running the same cycle between one pair a thousand
/// times raises it exactly as high as running it once, so a wash loop cannot
/// accumulate and no detector is needed for one.
///
/// **Capped by what the creditor may confer.** Between two accounts that may
/// confer nothing, every settlement stakes zero however much volume passes.
/// This is why the measure is stake rather than volume: settlement takes two
/// signatures and no delivery, so volume is free to fabricate, while a stake
/// is capped by a quantity the fabricator had to earn.
pub(crate) fn discharge_credit(state: &mut State, debtor: MemberId, creditor: MemberId, amount: u64) -> Res<()> {
    // What the creditor may confer as it stands now: their declared seed if
    // they are a seed member, otherwise their own capacity. Read here rather
    // than pinned at acceptance so the rule lives in one place; the two differ
    // only if the creditor's own backing moved while the obligation was
    // outstanding, and then the present figure is the honest one.
    //
    // **"Now" is after the reservation has followed the debt down.** Every
    // caller runs `rehold` first, because a capacity is read on the RESIDUAL
    // graph and the obligation being paid holds a reservation on it: where
    // that reservation ran through the creditor's own backing arcs, the
    // creditor's conferrable read before the release is the shadow of their
    // own loan. Measured — one seed member backing A for 100, A backing X and
    // Y for 100 each, Y backing S for 100: X lends S 100 covered, the
    // reservation runs U→A→Y→S and saturates U→A, which is X's only backing;
    // S pays, and X's stake on S reads 0.00 with the release after the stake
    // and 100.00 with it before. A creditor who honoured a loan and was paid
    // conferred nothing for it, by the accident of which path the solver
    // took. `tests/model.rs` holds the order.
    Conferrable::default().stake(state, debtor, creditor, amount);
    Ok(())
}

/// **What each payer may confer, read once per act, up to what it stakes.** A
/// stake is capped by what its creditor may confer — their declared seed if
/// they are a seed member, otherwise their own capacity — read on the residual
/// the act left, every hold settled first (`discharge_credit`'s note). A
/// payer's own stakes cannot raise the flow into it, since a path into the
/// payer through one of its own arcs would pass it twice, so its figure stands
/// for every stake it writes in one act, and one query answers them all.
///
/// **The query stops at the amount.** The edge takes `min(amount,
/// conferrable)`, so the figure is read up to the largest amount the payer
/// stakes in the act (`State::conferrable_minor_up_to`), and a payer that may
/// confer that much is never proved to confer more. The figure is kept with
/// the limit it was read at: under the limit it is the conferrable whole, at
/// it the conferrable is at least that, which answers every amount up to it,
/// and a later amount past a limit that was reached is read again at its own.
#[derive(Default)]
pub(crate) struct Conferrable {
    /// `(limit, figure)` per payer, as read.
    read: std::collections::BTreeMap<MemberId, (u64, u64)>,
    /// The most each payer is known to stake in the act, for the first read.
    most: std::collections::BTreeMap<MemberId, u64>,
}

impl Conferrable {
    /// Say that `creditor` stakes `amount` in this act, before any stake is
    /// written: its first read is then up to the largest it names, and no
    /// later amount asks again.
    pub(crate) fn expect(&mut self, creditor: MemberId, amount: u64) {
        let most = self.most.entry(creditor).or_insert(0);
        *most = (*most).max(amount);
    }

    /// Stake `debtor` from `creditor` by `amount`: the edge takes the peak of
    /// `min(amount, conferrable)`, so an amount at or under the edge moves
    /// nothing and asks nothing.
    pub(crate) fn stake(&mut self, state: &mut State, debtor: MemberId, creditor: MemberId, amount: u64) {
        if amount <= state.params.dust_minor() || creditor == debtor {
            return;
        }
        if state
            .edges
            .get(&(creditor as usize, debtor as usize))
            .is_some_and(|&e| e >= amount)
        {
            return;
        }
        // **φ of the conferrable**, read up to `ceil(amount / φ)`
        // (`Params::stake_read_limit`): a read that reaches its limit proves
        // the payer may stake the whole amount, one that falls short is the
        // whole conferrable and the stake is φ of it (`Params::stake_cap`).
        let need = state.params.stake_read_limit(amount);
        let (limit, figure) = match self.read.get(&creditor) {
            Some(&(limit, figure)) if figure < limit || need <= limit => (limit, figure),
            _ => {
                let most = state.params.stake_read_limit(self.most.get(&creditor).copied().unwrap_or(0));
                let limit = need.max(most);
                let figure = state.conferrable_minor_up_to(creditor, limit);
                self.read.insert(creditor, (limit, figure));
                (limit, figure)
            }
        };
        let cap = state.params.stake_cap(amount, limit, figure);
        state.record_stake(creditor, debtor, amount, cap);
    }
}

/// Re-hold exactly what a covered obligation still owes, after its
/// outstanding amount has moved.
///
/// The hold SHRINKS where it is, by route (`loss::shrink`): the share just
/// paid is released from the arcs that were holding it, and nothing else
/// moves. Not scaled arc by arc — scaling is inexact under integer rounding,
/// so `Σ committed` would drift from the book and invariant 2 asks for
/// equality, and a scaled-down flow is no longer a flow. And not re-solved: a
/// re-solve is a full network build per partial payment, paid by every
/// validator, where a shrink walks the routes the hold already names; a
/// covered partial payment costs what an uncovered one does
/// (`a_partial_settlement_costs_a_shrink_and_not_a_build`). First-come
/// conservatism is the rule the covered tier
/// already runs on — a reservation never reroutes an earlier one — and a
/// partial payment does not get to either.
///
/// The one reservation this still takes is for a covered row that holds
/// nothing and owes something, which no transition writes: it is kept so a
/// validator meeting one re-takes the hold rather than panicking, and falls to
/// the uncovered part where the residual cannot carry it.
pub(crate) fn rehold_public(state: &mut State, contract_id: ContractId) -> Res<()> {
    rehold(state, contract_id)
}

fn rehold(state: &mut State, contract_id: ContractId) -> Res<()> {
    let c = contract(state, contract_id)?;
    if !c.covered {
        return Ok(());
    }
    let live = matches!(c.status, ContractStatus::Active | ContractStatus::Expired);
    // What the row must hold is its COVERED part, which a payment reduces
    // first (`Contract::pay_down`): the seed is given back as the debtor
    // pays, and what stays owed past it is the creditor's own.
    let want = if live { c.covered_part() } else { 0 };
    // **A hold shrinks where it is; it is never re-solved.** For a DEFAULTED
    // claim that is §Recourse's load-bearing line — "the seed arc stays
    // committed until the defaulter repays the seed member" — and re-solving
    // broke it: the solver answers with whatever path the residual offers, so
    // a defaulter who honoured one trade with a third party handed it a cheaper
    // arc and the throttle landed on a seed member who was never substituted
    // (committed `{U_b: 300}` → `{U_a: 200}` on a cure of 100). For a LIVE claim
    // it is the cost: a re-solve is a network build per partial payment, free
    // to the payer and paid by every validator (`rehold_public` has the
    // figures). `loss::shrink` says the rest; a row closing gives everything
    // back through the same division, with nothing kept.
    // **A pooled claim gives back what it stops owing, and nothing else.** No
    // row names the pool's arcs, so there is nothing to shrink and nothing to
    // re-solve: the pool delivers `pooled` to the debtor, and withdrawing the
    // difference leaves it delivering `want` (`flow::withdraw`).
    // A live claim repaid past its cover holds nothing and is its creditor's
    // alone from there: covered no longer, which is the definition.
    // A guarantee stands behind the cover, so it goes with it: what the
    // inviter staked is paid (`sale::guarantee`).
    let lost_cover = live && want == 0;
    if c.pooled > 0 {
        let keep = want.min(c.pooled);
        if keep < c.pooled {
            // **A pool that does not carry the draw moves nothing**: the row
            // keeps saying what it draws, which is what the pool still holds
            // for it, and the audit names the pool (`pooled_row`,
            // `pool_routes`). Shrinking the row anyway would hide a pool that
            // is not a flow behind a row that agrees with nothing.
            let Some(_) = state.withdraw_pooled(c.debtor, c.pooled - keep) else {
                return Ok(());
            };
            let cm = contract_mut(state, contract_id)?;
            cm.pooled = keep;
            // The record of who stood behind it shrinks with it, in proportion.
            cm.sources = shrink_sources(&c.sources, keep);
            if lost_cover {
                cm.covered = false;
                cm.guarantor = None;
            }
        }
        return Ok(());
    }
    let total = c.held.amount();
    if total > 0 {
        let keep = want.min(total);
        if keep == total {
            return Ok(());
        }
        let (still, back) = crate::loss::shrink(&c.held, c.debtor as usize, keep, total);
        state.release_capacity(&back);
        let cm = contract_mut(state, contract_id)?;
        cm.held = still;
        if lost_cover {
            cm.covered = false;
            cm.guarantor = None;
        }
        return Ok(());
    }
    // Nothing held and something owed, which no transition writes. It
    // re-takes against the declaration rather than against what a seed
    // member has left after its own debts, because this is a covered claim
    // moving nowhere, not new cover (`State::seed_available`).
    if want > state.params.dust_minor() {
        let taken = state.reserve_capacity_again_minor(c.debtor, want);
        let cm = contract_mut(state, contract_id)?;
        match taken {
            Some(t) => {
                // Whatever the residual did not carry falls to the uncovered
                // part, so the row still holds exactly what it covers.
                cm.uncovered += want - t.amount().min(want);
                cm.hold(t);
            }
            None => cm.drop_cover(),
        }
    } else if live {
        // A covered part at or under dust is not worth a hold, and none is
        // none: the row is the creditor's own from here.
        contract_mut(state, contract_id)?.drop_cover();
    }
    Ok(())
}

/// A pooled claim's sources (`Contract.sources`) scaled down to `keep`, in
/// proportion to what each drew, exactly (`loss::allocate`); an entry scaled
/// to nothing is dropped.
pub(crate) fn shrink_sources(sources: &[(usize, u64)], keep: u64) -> Vec<(usize, u64)> {
    let amounts: Vec<u64> = sources.iter().map(|&(_, a)| a).collect();
    let total = amounts.iter().fold(0u64, |s, &a| s.saturating_add(a));
    let kept = crate::loss::allocate(&amounts, keep.min(total), total);
    sources
        .iter()
        .zip(kept)
        .filter(|&(_, a)| a > 0)
        .map(|(&(u, _), a)| (u, a))
        .collect()
}

pub(crate) fn require_active(state: &State, id: MemberId) -> Res<()> {
    match member(state, id)?.status {
        MemberStatus::Active => Ok(()),
        _ => Err(Error(ET_MEM_NOT_ACTIVE)),
    }
}
