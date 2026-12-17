//! What a seed member actually pays (the paper's §Recourse).
//!
//! The *bound* on a seed member's loss was exact and measured long before
//! this file existed; what was missing was the settlement of it. In a system
//! with no external redemption, "you lose 500" has to name something concrete,
//! and one constraint shapes the whole answer:
//!
//! > **In a closed system, the only way anyone can pay is to become a debtor.**
//! > There is no asset to hand over. "You lose 500" can only mean "you now owe
//! > 500 of goods and services."
//!
//! So when a covered debt defaults, two things happen at once and they are the
//! same event seen from either end:
//!
//! - **Substitution.** The covered part was owed to the COMMUNITY — the seller
//!   was paid at the sale, in negative debt that is somebody's balance now — so it is
//!   the community the seed members make whole, split by exactly what each one's
//!   seed arc carried. Each pays its share from its own balance where it holds
//!   one, and owes the community the rest as a LEG: an ordinary debt to the
//!   community that any balance it later receives pays down, as anybody's
//!   does.
//! - **Subrogation.** The defaulter's debt does not vanish; it now runs to the
//!   seed members as an IOU. Whatever the defaulter later receives pays them,
//!   automatically, because the community is already whole. This is classical
//!   subrogation arrived at from inside the model, and it is why repayment
//!   needs no special case here: only a new creditor.
//!
//! **Authorization.** Every discharge is authorised by the party who loses if
//! it is wrong. The loser is the seed member, and the seed member authorised
//! it at `DeclareSeed` — which is the reframing the ceremony needed. A
//! seed declaration is not a number, it is *a signed, standing consent to
//! inherit the debts of those the community's stakes reach through you, up to
//! this amount*, and §Adoption can finally say that sentence to a founding
//! seed member.
//!
//! **Where the flow goes, and why §Verification needs no new term.** §Recourse expected
//! invariant 2 to gain a second one — `Σ committed` = outstanding covered
//! *plus* absorbed-unpaid losses. It does not, because the committed flow
//! never leaves a live covered claim: the subrogated claim IS the original
//! obligation with its creditor moved, so it keeps the seed arc and the
//! defaulter's edges untouched. Three consequences fall out of that one
//! choice, and each is a property §Recourse asked for by another route:
//!
//! - **The defaulter's standing stays consumed.** A default does not release
//!   the flow it committed, and substitution does not release it either — so
//!   stealing still costs the thief exactly what they hold, once. Had the
//!   subrogated claim been released, the community paying a loss would have
//!   *restored* the member who caused it.
//! - **The seed member's seed stays drawn while its leg owes**, and is
//!   lifted as the leg is paid, by whoever pays it (`State::lifted`): the
//!   piece's hold stays where it is, holding the defaulter's standing, and
//!   the part of it the leg no longer owes stands against the seed no more,
//!   for new cover, for the withdrawal floor and in the audit's bounds.
//!   Unpaid absorbed losses throttle the declaration automatically, and
//!   §Stability's floor stops a withdrawal out from under them; a loss the
//!   seed member has paid is paid. Releasing the hold itself would hand the
//!   defaulter its standing back for the community to lose again
//!   (`tests/loss.rs`, `a_defaulter_whose_seed_member_pays_its_leg_draws_nothing_again`).
//! - **The reservation caches never move.** The pieces partition the original
//!   `Held` exactly, arc by arc, so `reserved` and `committed` are unchanged
//!   by construction rather than recomputed and checked.
//!
//! **The leg is uncovered, deliberately.** Covering it would draw on what
//! *others* have put behind the seed member — the loss cascading to the next
//! ring of seed members, which is exactly the path contagion §Recourse refuses.
//! Losses land on source arcs, not on paths.
//!
//! **The bottom of the waterfall.** If the seed member lets its leg fall due
//! unpaid, that is a public default of the seed member's own, which
//! substitutes nothing. Without an external asset the system cannot do better
//! and must not pretend to. What substitution buys is that a phantom
//! declaration **fails in public**.
//!
//! **What it deliberately does not provide is compensation.** A seed member
//! bears real expected loss and earns nothing; `prop:no-rent` keeps it that
//! way. Being a seed member stays a club good.

use edet_kernel::flow;

use crate::apply::{contract, contract_mut, debt_after, horizon, member_mut};
use crate::errors::*;
use crate::state::State;
use crate::types::*;

/// Substitute the seed members into a defaulted obligation, and subrogate the
/// defaulter's debt to them.
///
/// A no-op for a row the community never covered: an uncovered claim holds no
/// seed arc, so there is nobody to substitute and its creditor bears it alone
/// (§Recourse). That is also what stops the recursion — the legs minted here
/// are uncovered, so a default on one of them reaches this function and
/// returns immediately.
pub(crate) fn substitute(state: &mut State, contract_id: ContractId) -> Res<()> {
    let c = contract(state, contract_id)?;
    if !c.covered || c.held.seed.is_empty() {
        return Ok(());
    }
    // In seed member order, which `flow::reserve` already guarantees — so the
    // split is a function of state rather than of insertion history, like
    // every other quantity in the model.
    let shares: Vec<(usize, u64)> = c.held.seed.clone();
    let total: u64 = shares.iter().map(|&(_, f)| f).sum();
    if total == 0 {
        return Ok(());
    }
    // Defensive, and cheap next to what it prevents. The kernel already
    // guarantees a debtor never draws on their own seed arc — seed members
    // inside the measured set seed it nothing, which is the same clause that
    // stops a coalition seeding itself — so this cannot fire. If it ever
    // did, the split would mint a claim a member owed themselves, §Verification would
    // refuse it, and the audit runs on the COMMIT path: every honest node
    // would halt at once. A guard is the right shape for a failure whose blast
    // radius is the chain.
    if shares.iter().any(|&(u, _)| u as MemberId == c.debtor) {
        return Ok(());
    }
    if let Some(guarantor) = c.guarantor {
        return substitute_guarantor(state, &c, guarantor);
    }
    let weights: Vec<u64> = shares.iter().map(|&(_, f)| f).collect();
    // **Split by ROUTE, so every piece is still a flow.** A proportional split
    // of each arc gives each seed member a share of arcs its own seed never
    // reached, and the pieces stop being routes: the sums still reconstitute
    // the original arc for arc, so the audit stays green, but cure one piece
    // and what is left carries flow no source arrives at. Measured before this
    // moved: after a partial cure, 71,429 leaving an account with nothing
    // arriving at it. Routes divide without that, because a route can be cut to
    // any value and each piece is a route, and the division is exact --- it
    // partitions integers that are already there rather than rounding a ratio.
    //
    // The fallback is the old split, not a halt. A `Held` that will not
    // decompose is already broken, and the audit is what says so; refusing to
    // substitute here would leave the loss unallocated, which is worse.
    //
    // A circulation inside the hold (`flow::Cycle`) belongs to no seed member
    // and carries nothing to the debtor; it goes whole to the first piece,
    // where it stays a closed walk and every piece stays a flow.
    let edge_pieces = match flow::decompose(&c.held, c.debtor as usize) {
        Ok(d) => shares
            .iter()
            .enumerate()
            .map(|(i, &(u, _))| {
                let mine: Vec<flow::Path> = d.paths.iter().filter(|p| p.source == u).cloned().collect();
                let rings: &[flow::Cycle] = if i == 0 { &d.cycles } else { &[] };
                flow::from_parts(&mine, rings).edges
            })
            .collect(),
        Err(_) => split_edges(&c.held.edges, &weights, total),
    };

    // The amount each piece carries: the row's COVERED part, which is exactly
    // what it holds. Any remainder the shares do not reach goes to the first
    // piece, so the split never quietly destroys a fraction of the debt.
    let mut amounts: Vec<u64> = weights.clone();
    let residual = c.covered_part().saturating_sub(amounts.iter().sum::<u64>());
    amounts[0] += residual;

    // **Only the covered part moves.** What the creditor lent past the
    // debtor's capacity was theirs to risk (`Contract::uncovered`), and it
    // stays exactly where it was: the creditor's claim on the defaulter,
    // still in default, still carrying the panel between the original
    // parties. A payment in negative debt came off the covered part first, so
    // this is what the creditor lent past the debtor's capacity, less what it
    // was repaid in kind.
    // The seed members' pieces are then all subrogated claims, the first one
    // included, and the row keeps its own history as the creditor's
    // remnant.
    let remnant = c.uncovered;
    if remnant > 0 {
        let cm = contract_mut(state, contract_id)?;
        cm.outstanding = remnant;
        cm.original = remnant;
        cm.hold(Taken::nothing());
        cm.covered = false;
        cm.owed = Owed::Creditor;
    }

    let maturity_epoch = horizon(state.epoch, leg_epochs(state));
    for (i, &(u, f)) in shares.iter().enumerate() {
        let seed_member = u as MemberId;
        let held = flow::Held { edges: edge_pieces[i].clone(), seed: vec![(u, f)] };
        let piece = if i == 0 && remnant == 0 {
            // The original row becomes the first seed member's claim, so the
            // obligation keeps its own history — its id, its creation epoch,
            // the maturity it was booked under.
            let cm = contract_mut(state, contract_id)?;
            cm.creditor = seed_member;
            cm.outstanding = amounts[0];
            cm.original = amounts[0];
            cm.held = held;
            cm.owed = Owed::Creditor;
            // The consented arbitration channel STAYS, attestations and all.
            // It names the original parties on its own terms (`ArbTerms::
            // debtor`, `creditor`, `amount`), so the change of creditor here
            // does not reach it: the award is still the buyer's remedy against
            // the seller for non-delivery, minted between them and bounded by
            // the original amount, and never against U, who was never asked.
            // Dropping it here — because the row's creditor had changed —
            // closed the remedy in exactly the case arbitration exists for: a
            // buyer who withheld payment for non-delivery defaulted, and lost
            // both their standing and their panel.
            //
            // **No `pool_covered = false` belongs here.** A loss may be
            // mutualized once, and a flag cleared at this point would be
            // trying to stop a second layer paying a creditor the seed members
            // had just made whole — a job it cannot do, because both of the
            // early returns above leave before it. A claim covered solely by
            // its creditor's own arc takes that exit and stays covered: U
            // (2500) lending D 300 on U's own arc has the 300 written off, D
            // given back its whole standing, and an honest covenanter drained
            // to 200.60 — the defaulter released and the members who paid
            // holding nothing. **The tier is the whole of the rule**, and a
            // tier cannot be enforced by a flag cleared inside one branch of
            // something else. There is no layer under the uncovered tier
            // (§Recourse), which closes it at the tier.
            contract_id
        } else {
            subrogated_claim(state, &c, seed_member, amounts[i], held)?
        };
        // The community's loss lands on the seed member: paid from its balance
        // where it holds one, owed as a leg for the rest. A seed member who
        // was also the seller is no exception — it was paid at the sale like
        // any seller, and its seed stood behind the buyer like any seed.
        //
        // **The leg and the piece are one loss**, so the pair is kept: the
        // piece's hold stays on the seed arc until the defaulter pays, the leg
        // is the seed member's debt until it is paid, new cover nets the two
        // once (`State::seed_available`), and what the leg no longer owes is
        // lifted from the seed (`State::lifted`). A share the balance paid
        // whole is a leg closed as it is written, its room lifted at once.
        if let Some(leg) = substitution_leg(state, seed_member, amounts[i], maturity_epoch)? {
            member_mut(state, seed_member)?.legs.push((leg, piece));
        }
    }
    Ok(())
}

/// **The loss of a guaranteed row lands on its guarantor**: the member that
/// invited the defaulter and stood behind its first purchase
/// (`Contract::guarantor`, `sale::guarantee`). One piece, the whole covered
/// part keeping the whole hold, held by the guarantor as a subrogated claim;
/// one leg, the guarantor's own debt to the community, paid from its balance
/// first (`substitution_leg`); the pair kept as every substitution keeps it.
/// The seed members whose arcs the hold runs over pay nothing: the hold stays
/// until the defaulter pays, which is the trace every default leaves, and
/// stands against their seed until the inviter's leg is paid
/// (`State::lifted`); the debt is the inviter's. A guarantor that is itself a seed
/// member nets the pair once like any other (`State::leg_overlap`). The
/// creditor's remnant, what it lent past the cover, stays where every
/// substitution leaves it.
fn substitute_guarantor(state: &mut State, c: &Contract, guarantor: MemberId) -> Res<()> {
    let amount = c.covered_part();
    let remnant = c.uncovered;
    let maturity_epoch = horizon(state.epoch, leg_epochs(state));
    let piece = if remnant == 0 {
        let cm = contract_mut(state, c.id)?;
        cm.creditor = guarantor;
        cm.outstanding = amount;
        cm.original = amount;
        cm.owed = Owed::Creditor;
        cm.guarantor = None;
        c.id
    } else {
        let cm = contract_mut(state, c.id)?;
        cm.outstanding = remnant;
        cm.original = remnant;
        cm.hold(Taken::nothing());
        cm.covered = false;
        cm.owed = Owed::Creditor;
        cm.guarantor = None;
        subrogated_claim(state, c, guarantor, amount, c.held.clone())?
    };
    if let Some(leg) = substitution_leg(state, guarantor, amount, maturity_epoch)? {
        member_mut(state, guarantor)?.legs.push((leg, piece));
    }
    Ok(())
}

/// **How far out a leg is written**: `k::LEG_TERMS` of the chain's terms, so
/// the seed member has that long to pay its share by what it sells before the
/// levy lends it.
fn leg_epochs(state: &State) -> u64 {
    state
        .params
        .min_maturity_epochs
        .saturating_mul(edet_kernel::constants::LEG_TERMS)
}

/// One more subrogated claim: the same debtor, the same default, a new
/// creditor, and the slice of the original augmentation that this
/// seed member's arc carried.
fn subrogated_claim(
    state: &mut State,
    original: &Contract,
    seed_member: MemberId,
    amount: u64,
    held: flow::Held,
) -> Res<ContractId> {
    let id = state.next_contract;
    state.next_contract += 1;
    state.contracts.insert(
        id,
        Contract {
            id,
            debtor: original.debtor,
            creditor: seed_member,
            outstanding: amount,
            original: amount,
            maturity_epoch: original.maturity_epoch,
            // Still in default. Substitution settles who is owed, never
            // whether the debt was paid — and a repaying sale is the way out
            // of it, for the same debtor, under the same rule, toward whoever
            // holds the claim now.
            status: ContractStatus::Expired,
            created_epoch: original.created_epoch,
            accepted_epoch: original.accepted_epoch,
            owed: Owed::Creditor,
            covered: true,
            uncovered: 0,
            held,
            pooled: 0,
            sources: Vec::new(),
            arb: None,
            arb_attestations: Default::default(),
            arb_awarded: false,
            arb_award: 0,
            guarantor: None,
            lent: 0,
            send: None,
        },
    );
    // `debt_out` is deliberately NOT touched: the defaulter owed this before
    // the split and owes exactly the same after it. The pieces partition the
    // original amount, so the cached total and the book move together by
    // moving not at all.
    Ok(id)
}

/// The seed member's share of the community's loss: paid from its own balance
/// where it holds one, and owed to the community as a LEG for the rest.
///
/// **Uncovered**, and that is the load-bearing word. A covered leg would draw
/// on what others have put behind this seed member — the loss walking one hop
/// further out through the graph, which is the path contagion the model
/// refuses. The sanction lives at the source arc, and this is the source arc's
/// bill. Owed to the community, a leg names no creditor: the row's creditor is
/// its debtor, which is how a debt nobody holds is written.
///
/// Its balance first, oldest negative debt first, because a member holding a balance
/// owes nothing, and a leg written beside a balance would be both at once.
///
/// **A share the balance pays whole is a leg written and paid**: the row is
/// booked closed as it is written, owing nothing, and kept beside its piece
/// like any leg (`Member.legs`). The pair is what every reader of a default's
/// room reads, so the room the piece holds on the seed is lifted at once
/// (`State::lifted`), for new cover, for the withdrawal floor and in the
/// audit's bounds, as it is for a leg its seed member pays by selling; the
/// piece's hold stays, so the defaulter's standing stays consumed until it
/// pays. Without the row the balance would pay the community and the room
/// stand held until the defaulter paid: the lock §Recourse removes. Returns
/// the leg, `None` only for a share of nothing.
fn substitution_leg(
    state: &mut State,
    seed_member: MemberId,
    amount: u64,
    maturity_epoch: u64,
) -> Res<Option<ContractId>> {
    // Zero, not dust: the share of the community's loss is exact, and
    // dropping a dust-sized one would leave a unit of somebody's balance with
    // no debt behind it.
    let from_balance = amount.min(crate::apply::member(state, seed_member)?.pos);
    if from_balance > 0 {
        crate::sale::spend_oldest(state, seed_member, from_balance)?;
    }
    if amount == 0 {
        return Ok(None);
    }
    if from_balance == amount {
        // Closed as `sale::close_if_paid` closes a leg paid before its date:
        // nothing owed, nothing held, nothing lent, its debtor named where a
        // creditor would stand. No debt is written, so `debt_out` and the
        // day's counters stay where they are.
        let id = state.next_contract;
        state.next_contract += 1;
        state.contracts.insert(
            id,
            Contract {
                id,
                debtor: seed_member,
                creditor: seed_member,
                outstanding: 0,
                original: amount,
                maturity_epoch,
                status: ContractStatus::Settled,
                created_epoch: state.epoch,
                accepted_epoch: state.epoch,
                owed: Owed::Community,
                covered: false,
                uncovered: 0,
                held: Default::default(),
                pooled: 0,
                sources: Vec::new(),
                arb: None,
                arb_attestations: Default::default(),
                arb_awarded: false,
                arb_award: 0,
                guarantor: None,
                lent: 0,
                send: None,
            },
        );
        return Ok(Some(id));
    }
    let amount = amount - from_balance;
    // Before the row, as everywhere else a claim is minted: `dispatch` has no
    // rollback, so a checked add evaluated after the insert would leave a leg
    // on the book with nothing behind it in the seed member's cached debt.
    let debt_out = debt_after(state, seed_member, amount)?;
    let id = state.next_contract;
    state.next_contract += 1;
    state.contracts.insert(
        id,
        Contract {
            id,
            debtor: seed_member,
            creditor: seed_member,
            outstanding: amount,
            original: amount,
            maturity_epoch,
            status: ContractStatus::Active,
            created_epoch: state.epoch,
            accepted_epoch: state.epoch,
            owed: Owed::Community,
            covered: false,
            uncovered: amount,
            held: Default::default(),
            pooled: 0,
            sources: Vec::new(),
            arb: None,
            arb_attestations: Default::default(),
            arb_awarded: false,
            arb_award: 0,
            guarantor: None,
            lent: 0,
            send: None,
        },
    );
    let m = member_mut(state, seed_member)?;
    m.debt_out = debt_out;
    m.rep.d_in_minor = m.rep.d_in_minor.saturating_add(amount);
    Ok(Some(id))
}

/// Shrink a defaulted claim's hold to `keep` of its `total`, arc by arc, and
/// return `(what still stands, what is given back)`.
///
/// **This is §Recourse's load-bearing line, made true.** "The seed arc stays
/// committed until the defaulter repays the seed member" assumes the hold that
/// remains after a partial repayment sits where the old one sat. Re-solving it
/// does not: `flow::reserve` answers with whatever augmenting path the residual
/// offers, in seed member id order, so a defaulter who honours one ordinary
/// trade with a third party gives the solver a cheaper arc to find and the
/// throttle moves onto a seed member who was never substituted. Measured
/// before this existed: D covered on U_b alone, default, one honoured uncovered
/// purchase from U_a, cure 100 → **committed `{U_b: 300}` → `{U_a: 200}`** —
/// U_b free to cover 300 again having absorbed a loss it has not paid, and
/// U_a's seed frozen indefinitely by a claim owed to somebody else.
///
/// So a repayment releases exactly the share it paid, on the arcs that were
/// holding it, and nothing else moves. The two pieces sum to the original arc
/// for arc, which is what lets the caller give back the second one and leave
/// `reserved` and `committed` exact.
///
/// The two sides are allocated differently on purpose. The **edges** take the
/// same per-arc largest-remainder split the subrogation uses, with the shares
/// being "still owed" and "just paid". The **seed** side is allocated
/// GLOBALLY, because it is the quantity §Verification invariant 2 compares against the
/// book — the kept shares must sum to `keep` exactly, and a per-entry split
/// does not: two entries of 1 keeping 1 of 2 would each round their own share
/// up and keep 2.
pub(crate) fn shrink(held: &flow::Held, debtor: usize, keep: u64, total: u64) -> (flow::Held, flow::Held) {
    let weights: Vec<u64> = held.seed.iter().map(|&(_, a)| a).collect();
    // The seed side is allocated globally and that does not change: it is the
    // quantity §Verification invariant 2 compares against the book, and it is
    // what keeps a partial repayment from moving a loss off the seed member
    // that absorbed it.
    let kept = allocate(&weights, keep, total);

    // The EDGE side splits by ROUTE, never per arc. A per-arc proportional
    // split does not preserve a route: the two pieces sum back to the original
    // arc for arc while neither is a flow. Cutting the routes keeps both halves
    // flows, and the arc totals are then sums of integers rather than rounded
    // ratios, so they cannot drift from `reserved`.
    if let Ok(d) = flow::decompose(held, debtor) {
        let paths = d.paths;
        let mut still_paths: Vec<flow::Path> = Vec::new();
        let mut back_paths: Vec<flow::Path> = Vec::new();
        for (i, &(u, _)) in held.seed.iter().enumerate() {
            let mine: Vec<&flow::Path> = paths.iter().filter(|p| p.source == u).collect();
            let vals: Vec<u64> = mine.iter().map(|p| p.value).collect();
            let mine_total: u64 = vals.iter().sum();
            // Each seed member's own kept share, spread over its own routes.
            let take = allocate(&vals, kept[i].min(mine_total), mine_total);
            for (j, pth) in mine.iter().enumerate() {
                if take[j] > 0 {
                    still_paths.push(flow::Path { source: pth.source, arcs: pth.arcs.clone(), value: take[j] });
                }
                if pth.value > take[j] {
                    back_paths.push(flow::Path {
                        source: pth.source,
                        arcs: pth.arcs.clone(),
                        value: pth.value - take[j],
                    });
                }
            }
        }
        // A circulation is kept in the same proportion as the debt, cut as a
        // whole walk so both halves stay closed. Split arc by arc instead, the
        // two halves stop being flows, and a partial payment of a hold that
        // sums two flows fails the audit and halts the chain.
        let mut still_rings: Vec<flow::Cycle> = Vec::new();
        let mut back_rings: Vec<flow::Cycle> = Vec::new();
        for ring in d.cycles {
            let stay = (ring.value as u128 * keep as u128 / total.max(1) as u128) as u64;
            if stay > 0 {
                still_rings.push(flow::Cycle { arcs: ring.arcs.clone(), value: stay });
            }
            if ring.value > stay {
                back_rings.push(flow::Cycle { arcs: ring.arcs, value: ring.value - stay });
            }
        }
        return (flow::from_parts(&still_paths, &still_rings), flow::from_parts(&back_paths, &back_rings));
    }

    // Same fallback as `substitute`: a hold that will not decompose is already
    // broken, and halting a discharge is not the way to report it.
    let pieces = split_edges(&held.edges, &[keep, total - keep], total);
    let mut still = flow::Held { edges: pieces[0].clone(), seed: Vec::new() };
    let mut back = flow::Held { edges: pieces[1].clone(), seed: Vec::new() };
    for (i, &(u, had)) in held.seed.iter().enumerate() {
        if kept[i] > 0 {
            still.seed.push((u, kept[i]));
        }
        if had > kept[i] {
            back.seed.push((u, had - kept[i]));
        }
    }
    (still, back)
}

/// Allocate `keep` across `amounts` in proportion to them — largest remainder,
/// ties by index — so the shares sum to exactly `keep` whenever
/// `keep <= total = Σ amounts`.
pub(crate) fn allocate(amounts: &[u64], keep: u64, total: u64) -> Vec<u64> {
    let mut out = vec![0u64; amounts.len()];
    if total == 0 {
        return out;
    }
    let mut assigned = 0u64;
    let mut remainders: Vec<(u128, usize)> = Vec::with_capacity(amounts.len());
    for (i, &a) in amounts.iter().enumerate() {
        // `u128`: a share times an amount is a product of two minor-unit
        // quantities and would wrap a `u64` well inside the range a real ledger
        // reaches.
        let num = a as u128 * keep as u128;
        let q = (num / total as u128) as u64;
        out[i] = q;
        assigned += q;
        remainders.push((num % total as u128, i));
    }
    remainders.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut left = keep.saturating_sub(assigned);
    for &(_, i) in &remainders {
        if left == 0 {
            break;
        }
        // Never above what that entry actually held: the shares are a partition
        // of the old hold, not a fresh reservation.
        if out[i] < amounts[i] {
            out[i] += 1;
            left -= 1;
        }
    }
    out
}

/// Split each held edge across the seed members in proportion to what their
/// arcs carried, exactly.
///
/// Largest remainder, ties by index, so every unit of every arc lands
/// somewhere and the pieces sum to the original arc for arc. Exactness is the
/// whole requirement: `reserved` and `committed` are the cached sum of every
/// live obligation's `Held`, and §Verification invariant 2 compares them for equality
/// rather than closeness — a split that lost a minor unit would make the two
/// views of one fact disagree with nothing having gone wrong.
///
/// A piece is *not* an augmenting path in its own right, and does not need to
/// be. Every invariant over `Held` is additive across obligations that share a
/// debtor — which these do, all of them — so the sums the audit checks are
/// the sums it checked before. What a piece is, is the share of one
/// augmentation that one seed member's arc carried, which is exactly what a
/// subrogated claim should hold.
fn split_edges(edges: &[((usize, usize), u64)], weights: &[u64], total: u64) -> Vec<Vec<((usize, usize), u64)>> {
    let k = weights.len();
    let mut out: Vec<Vec<((usize, usize), u64)>> = vec![Vec::new(); k];
    for &(key, amount) in edges {
        let mut alloc = vec![0u64; k];
        let mut assigned: u64 = 0;
        // `u128` throughout: an amount times a weight is a product of two
        // minor-unit quantities and would wrap a `u64` well inside the range
        // a real ledger reaches.
        let mut remainders: Vec<(u128, usize)> = Vec::with_capacity(k);
        for (i, &w) in weights.iter().enumerate() {
            let num = amount as u128 * w as u128;
            let q = (num / total as u128) as u64;
            alloc[i] = q;
            assigned += q;
            remainders.push((num % total as u128, i));
        }
        remainders.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut left = amount.saturating_sub(assigned);
        for &(_, i) in &remainders {
            if left == 0 {
                break;
            }
            alloc[i] += 1;
            left -= 1;
        }
        for (i, a) in alloc.into_iter().enumerate() {
            if a > 0 {
                out[i].push((key, a));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one property the split must have: every unit lands somewhere, and
    /// the pieces sum to the original arc for arc. Checked over uneven weights
    /// and amounts that do not divide, because those are the cases where a
    /// naive proportional split silently loses a unit.
    #[test]
    fn the_edge_split_is_exact_however_it_divides() {
        for weights in [vec![1u64, 2, 7], vec![3, 3], vec![1, 1, 1, 1], vec![999_983, 17]] {
            let total: u64 = weights.iter().sum();
            for amount in [1u64, 2, 7, 100, 12_345, 999_999] {
                let edges = vec![((0usize, 1usize), amount), ((1, 2), amount + 3)];
                let pieces = split_edges(&edges, &weights, total);
                assert_eq!(pieces.len(), weights.len());
                for (key, want) in [((0usize, 1usize), amount), ((1, 2), amount + 3)] {
                    let got: u64 = pieces
                        .iter()
                        .flat_map(|p| p.iter())
                        .filter(|&&(k, _)| k == key)
                        .map(|&(_, a)| a)
                        .sum();
                    assert_eq!(got, want, "weights {weights:?}, amount {amount}: arc {key:?} lost or gained");
                }
            }
        }
    }

    /// `allocate` must sum to exactly `keep`, and never hand an entry more than
    /// it held. Both matter: the first is what §Verification invariant 2 compares against
    /// the book, and the second is what makes the shares a partition of an
    /// existing hold rather than a fresh reservation.
    ///
    /// The awkward case is the one a per-entry split gets wrong — two entries of
    /// 1 keeping 1 of 2 would each round its own share up and keep 2.
    #[test]
    fn the_seed_allocation_sums_to_exactly_what_is_kept() {
        for amounts in [vec![1u64, 1], vec![1, 2, 7], vec![3, 3], vec![999_983, 17], vec![5], vec![2, 2, 2, 2]] {
            let total: u64 = amounts.iter().sum();
            for keep in 0..=total.min(64) {
                let got = allocate(&amounts, keep, total);
                assert_eq!(got.iter().sum::<u64>(), keep, "amounts {amounts:?}, keep {keep}: {got:?}");
                for (i, &g) in got.iter().enumerate() {
                    assert!(g <= amounts[i], "amounts {amounts:?}, keep {keep}: entry {i} grew to {g}");
                }
            }
            assert_eq!(allocate(&amounts, total, total), amounts, "keeping everything moves nothing");
        }
    }

    /// The two sides of a shrink partition the old hold exactly: what stays plus
    /// what is given back is what was held, arc for arc and seed member for
    /// seed member. That is what lets the caller release the second piece and
    /// leave `reserved` and `committed` exact.
    #[test]
    fn a_shrink_partitions_the_hold_it_came_from() {
        let held = flow::Held {
            edges: vec![((0, 1), 1000), ((1, 3), 1000), ((0, 2), 1001), ((2, 3), 1001)],
            seed: vec![(0, 2001)],
        };
        let total = held.amount();
        for keep in 0..=total {
            let (still, back) = shrink(&held, 3, keep, total);
            assert_eq!(still.amount(), keep, "keep {keep}");
            assert_eq!(back.amount(), total - keep, "keep {keep}");
            for &(k, had) in &held.edges {
                let get = |h: &flow::Held| h.edges.iter().filter(|&&(x, _)| x == k).map(|&(_, a)| a).sum::<u64>();
                assert_eq!(get(&still) + get(&back), had, "keep {keep}: arc {k:?} lost or gained");
            }
        }
    }

    /// Every node but the debtor passes on what reaches it: the property the
    /// audit reads, stated over one hold.
    fn conserved(h: &flow::Held, debtor: usize) -> bool {
        use std::collections::BTreeMap;
        let mut net: BTreeMap<usize, i128> = BTreeMap::new();
        for &(u, a) in &h.seed {
            *net.entry(u).or_insert(0) += a as i128;
        }
        for &((a, b), w) in &h.edges {
            *net.entry(a).or_insert(0) -= w as i128;
            *net.entry(b).or_insert(0) += w as i128;
        }
        net.iter().all(|(&n, &v)| n == debtor || v == 0)
    }

    /// **A shrink of a hold carrying a circulation leaves two flows.** A
    /// hold that sums two flows into one debtor can carry
    /// `1 -> 2` from one and `2 -> 1` from the other: conserved, so the audit
    /// passes it, but not a set of routes. The decomposition refused it, the
    /// shrink fell back to splitting arc by arc, and a partial netting of such
    /// a hold left one piece holding a unit more on a seed arc than on the
    /// arcs leaving it — the audit's "not a conserved flow", on every node,
    /// found by `just swarm-support` in honest members trading by purchase.
    ///
    /// Mutation that bites: send a hold with a circulation to the arc split.
    #[test]
    fn a_shrink_of_a_hold_carrying_a_circulation_leaves_two_flows() {
        let held = flow::Held {
            edges: vec![((0, 1), 7609), ((0, 2), 3000), ((1, 2), 1467), ((1, 3), 7089), ((2, 1), 947), ((2, 3), 3520)],
            seed: vec![(0, 10_609)],
        };
        assert!(conserved(&held, 3));
        let total = held.amount();
        for keep in (0..=total).step_by(7).chain([1, total - 1, 3538]) {
            let (still, back) = shrink(&held, 3, keep, total);
            assert!(conserved(&still, 3), "keep {keep}: what stays is not a flow: {still:?}");
            assert!(conserved(&back, 3), "keep {keep}: what goes back is not a flow: {back:?}");
            assert_eq!(still.amount(), keep, "keep {keep}");
            for &(k, had) in &held.edges {
                let get = |h: &flow::Held| h.edges.iter().filter(|&&(x, _)| x == k).map(|&(_, a)| a).sum::<u64>();
                assert_eq!(get(&still) + get(&back), had, "keep {keep}: arc {k:?} lost or gained");
            }
        }
    }

    /// A single seed member takes the whole arc, with no rounding anywhere —
    /// the common case in a small community, and the one where an off-by-one
    /// would be least visible.
    #[test]
    fn a_single_seed_member_takes_the_whole_augmentation() {
        let edges = vec![((0usize, 1usize), 250_000u64), ((1, 2), 250_000)];
        let pieces = split_edges(&edges, &[250_000], 250_000);
        assert_eq!(pieces, vec![edges]);
    }
}
