//! Transition application: validate against current state, then mutate.
//!
//! No code path here may panic on any input: every lookup returns a named
//! error, including "impossible" ones — a validator must survive arbitrary
//! transactions.

mod contracts;
mod cranks;
mod gate;
mod governance;
mod helpers;
mod membership;
mod rings;
mod signer;
#[cfg(test)]
mod tests;

use edet_kernel::constants as k;

use crate::errors::*;
use crate::state::State;
use crate::tx::Tx;
use crate::types::*;

use contracts::{arb_attest, extend, list_beneficiaries, mark_expired};
pub(crate) use contracts::{below_installment_floor, check_arb, open_obligation, record_paid};
pub(crate) use cranks::sweep_cranks;
use gate::bond_gate;
pub use governance::{adoption_threshold, silence_wait_epochs, takes_effect_at};
use governance::{assent, propose, withdraw};
pub(crate) use helpers::{
    contract, contract_mut, debt_after, discharge_credit, horizon, key_is_claimed, member, member_mut, rehold_public,
    require_active, require_buyer_signed, require_signed, Conferrable,
};
use membership::{
    declare_seed, exit, register_guardians, rotate_finalize, rotate_request, rotate_veto, set_consensus_key, stay,
};
pub use rings::ring_sweep_visits;
pub(crate) use signer::signs_as_buyer;
pub use signer::{authorises, retired_key_signs_as_buyer};

/// Apply one transaction. `signers` are the keys whose signatures the driver
/// has already verified over this transaction. `tx_id` is the caller-computed
/// envelope digest (`edet_node::block::SignedTx::id`) and `not_after_epoch`
/// its claimed validity window — `edet_state` stays the pure state machine
/// and never learns about `SignedTx` itself, so both are passed in rather
/// than derived here.
///
/// Replay/expiry/window are checked BEFORE dispatch, in this exact
/// order — epoch first (the window checks below are meaningless against a
/// stale `state.epoch`), then expiry, then the window ceiling, then replay —
/// and `tx_id` is recorded as applied UNCONDITIONALLY, regardless of whether
/// the dispatched transition below then succeeds or fails.
///
/// That last part is the non-obvious half. If a rejected transaction left no
/// trace, an attacker could hold a transaction that fails today (say,
/// insufficient capacity) and replay the identical signed bytes later, once
/// it WOULD succeed — exactly the attack this whole mechanism exists to
/// close, just deferred past the point a reviewer would think to look. The
/// cost is that a legitimately failed transaction must be re-signed with a
/// fresh nonce to retry; the client already does this for every other
/// rejection reason, so this is not a new burden, just an existing one
/// applied one case further.
pub fn apply(
    state: &mut State,
    tx: Tx,
    tx_id: [u8; 32],
    not_after_epoch: u64,
    signers: &[Key],
    now_secs: u64,
) -> Res<()> {
    apply_with_cache(state, tx, tx_id, not_after_epoch, signers, now_secs, &mut crate::bond::GateCache::default())
}

/// `apply`, with the write gate's `seed_reach` memo carried across calls.
///
/// **`apply` stays the definition.** The memo answers the gate's threshold
/// tests from a lower bound where it passes and recomputes exactly where it
/// does not, so the two reach the same verdict on every state — and the state
/// harness computes both before every transition in the tree and panics on a
/// disagreement, rather than leaving the property to a probe that remembers to
/// look.
#[allow(clippy::too_many_arguments)]
pub fn apply_with_cache(
    state: &mut State,
    tx: Tx,
    tx_id: [u8; 32],
    not_after_epoch: u64,
    signers: &[Key],
    now_secs: u64,
    gate: &mut crate::bond::GateCache,
) -> Res<()> {
    state.begin_block(now_secs);
    if not_after_epoch < state.epoch {
        return Err(Error(ET_TX_EXPIRED));
    }
    if not_after_epoch > horizon(state.epoch, k::MAX_TX_LIFETIME_EPOCHS) {
        return Err(Error(ET_TX_WINDOW_TOO_LONG));
    }
    if state.is_applied(&tx_id, not_after_epoch) {
        return Err(Error(ET_TX_REPLAY));
    }
    // **The gate is the door, and a replay id is durable state.**
    //
    // `applied_by_expiry` is hashed into the state root
    // (`root`) and retained for up to `MAX_TX_LIFETIME_EPOCHS`, so recording
    // one IS a write — and `bond_gate`'s own note says what a write must never
    // be: *"submit transitions designed to fail, consume a consensus round and
    // a durable write for each, and pay nothing"*. Recording before the gate
    // was exactly that, because the two branches that refuse there charge
    // nothing on the way out. Measured: a member at their ceiling wrote **200**
    // ids with **0.00** encumbered, and two fresh keys signing a `Sale`
    // between themselves wrote **100** for a `Due::Unpayable` refusal — no
    // account, no standing, no headroom.
    //
    // So an envelope refused at the gate leaves nothing behind: it was never
    // admitted. What that gives up is the uniformity the old note argued for,
    // and the argument does not survive being measured — a gate refusal is
    // about the SUBMITTER's write budget rather than about the transition's
    // terms, so it taxes an honest pair (who must re-collect signatures after a
    // moment at their ceiling) while bounding an attacker not at all, since
    // fresh keys mint fresh envelopes for free. The deferred replay the policy
    // exists to close is a rejection at DISPATCH — the transition attempted
    // against the ledger's economic state and refused by it — and every one of
    // those still spends its id, which is what `adversarial.rs` pins.
    let (charged, sponsor) = bond_gate(state, &tx, signers, gate)?;
    let permissionless = crate::bond::is_permissionless(&tx);
    let subject = crate::bond::self_act_subject(&tx);
    let forward = matches!(tx, Tx::CorridorForward { .. });
    state.record_applied(tx_id, not_after_epoch);
    let outcome = dispatch(state, tx, signers, sponsor, not_after_epoch);
    // What its listing relieved is staked by the next transaction a member signs
    // (`sale::stake_relieved`): only once this one has succeeded.
    if outcome.is_ok() {
        crate::sale::stake_relieved(state, signers);
        stamp_signers(state, signers);
    }
    // An envelope that failed because it was not AUTHORISED never spends the
    // id, and the bond charged for it is returned. `tx_digest` covers
    // `(tx, nonce, not_after_epoch)` and deliberately not `signers`, so an
    // envelope with a co-signature stripped out is a different wire message
    // with the SAME id — and the pending-signature pool gossips
    // partially-signed envelopes network-wide by design, so the under-signed
    // copy exists before the complete one. Burning the id on it let anyone
    // who saw a request permanently kill the genuine transaction for free,
    // and bill its bond to a party who never submitted anything.
    //
    // **Without `refund`, the second half of that sentence is prose.** With
    // the id released and the BOND not: measured, a `Sale` replayed with
    // the creditor's signature stripped moves the debtor's encumbrance
    // 0.00 → 20.00 and leaves it there, so the griefing the paragraph
    // describes is half-live — repeat it and the victim's headroom is gone,
    // and then their own honest traffic starts arming
    // `bond_denied_this_epoch` for the forfeiture crank. `refund` is the
    // other half. **Check that a claim's MEASUREMENT exists, not that its
    // wording matches.**
    //
    // This does not reopen the deferred replay the record-before-dispatch
    // policy closes. That attack holds a transaction which fails for an
    // ECONOMIC reason today and replays it when it would succeed; those
    // rejections still spend the id, exactly as before. What is released here
    // is only the case where the presented signatures did not authorise the
    // transition at all — an envelope that authorised nothing, and whose
    // retry is the genuinely-signed transaction the parties intended.
    //
    // **A corridor forward refused at dispatch is refunded and forgotten
    // too.** The gate charges the inbound corridor row for it, which signed
    // nothing and submitted nothing: anybody may crank a forward on a
    // partner's evidence, and a forward the row cannot fund, or that its
    // stale cap or the amount's floor refuses, is tried again by every
    // validator's service until the send's wait is over. Charged, every such
    // attempt would spend the row's allowance and then its headroom, and a
    // partner's one unfundable send would price the hub's forwards for that
    // partner out until the wait ends. Refunded and forgotten, a refused
    // forward keeps nothing, as a crank's refusal keeps nothing, and the
    // envelope applies the day it can; what bounds the attempts is the
    // ingress's crank bucket, as for any crank.
    if outcome == Err(Error(ET_MEM_NOT_SIGNER))
        || outcome == Err(Error(ET_ROT_NEW_KEY_UNSIGNED))
        || (forward && outcome.is_err())
    {
        state.forget_applied(&tx_id, not_after_epoch);
        refund(state, charged);
    } else if outcome.is_err() && matches!(charged, Charged::Free | Charged::Drawn) {
        // **A refused free class is priced, or it is forgotten.** A zero on
        // the schedule is justified by the transition destroying its own
        // precondition, and a refusal destroys nothing — so a free class that
        // fails at dispatch was, until here, an unbounded durable write: fifty
        // `Exit`s by a member who owes something wrote fifty ids, and a
        // keyless `RotateFinalize` wrote fifty more, each hashed into a replay
        // bucket the root re-encodes whole (110 ms per block per million ids).
        //
        // A crank carries no signature to defer and mutated nothing to protect
        // (`bond::is_permissionless`), so its id goes. A signed free class
        // keeps the deferred-replay defence — `Exit` and a lowering
        // `DeclareSeed` fail now and succeed later, and a replayed one is an
        // involuntary act — but the write is paid for: one allowance slot of
        // the first signer in canonical order who has one. Where nobody
        // present has a slot, nothing is kept, because a durable write nobody
        // paid for is the channel this branch closes; what that gives up is
        // the deferred-replay defence for a member with no allowance, whose
        // replayed `Exit` is their own signed intent arriving late.
        if permissionless || !price_refusal(state, subject, signers) {
            state.forget_applied(&tx_id, not_after_epoch);
        }
    }
    outcome
}

/// **Every member that signed a transition that applied has signed at this
/// epoch** (`Member.last_signed_epoch`), which keeps a seed member's vote from
/// lapsing for silence (`State::live_seed_minor`). After dispatch and only on
/// success: a refused envelope is no signature the ledger acted on, or a
/// hollow founder keeps its vote by submitting refusals. A row the
/// transition seated is stamped too, since its key signed. One write per
/// member per epoch at most.
fn stamp_signers(state: &mut State, signers: &[Key]) {
    let epoch = state.epoch;
    for key in signers {
        let Some(id) = state.member_signing(key) else { continue };
        if state.members.get(&id).is_some_and(|m| m.last_signed_epoch != epoch) {
            if let Ok(m) = member_mut(state, id) {
                m.last_signed_epoch = epoch;
            }
        }
    }
}

/// Spend one allowance slot for a free-class envelope the ledger refused —
/// the first signer in canonical order with a slot left. `false` when nobody
/// present has one, in which case the caller keeps nothing.
fn price_refusal(state: &mut State, subject: Option<MemberId>, signers: &[Key]) -> bool {
    // The row's own seat slot, by the rule the gate spends it under: the
    // transition is about this row and nobody else, the row's own key signed,
    // and it has no allowance of its own. Nobody burns another member's slot,
    // and a refused first write is not retried free.
    if let Some(id) = subject {
        let own = state.members.get(&id).is_some_and(|m| {
            m.seat_slot && matches!(m.status, MemberStatus::Active) && signers.iter().any(|s| m.has_key(s))
        });
        if own && crate::bond::free_remaining(state, id) == 0 {
            if let Some(m) = state.members.get_mut(&id) {
                m.seat_slot = false;
                return true;
            }
        }
    }
    let payer = crate::bond::payers(state, signers)
        .into_iter()
        .find(|&id| crate::bond::free_remaining(state, id) > 0);
    match payer.and_then(|id| state.members.get_mut(&id)) {
        Some(m) => {
            m.bond_free_used += 1;
            true
        }
        None => false,
    }
}

/// Does every id this transaction names exist on the ledger yet?
///
/// Issued means below the next id to be handed out; a retired row's id is
/// issued and fails at dispatch as it always did. An envelope naming an id from
/// the future cannot succeed now, so the node's ingress asks this and keeps it
/// out of the mempool rather than spending a block slot on a refusal
/// (`serve::core::NodeCore::submit`). It is deliberately NOT a rule `apply`
/// enforces ahead of the replay record: the deferred-replay policy is uniform
/// — a refused signed envelope spends its id where somebody can pay for it —
/// and a second answer for one shape of refusal would be a second policy.
pub fn names_issued_ids(state: &State, tx: &Tx) -> Res<()> {
    let member = |id: MemberId| if id < state.next_member { Ok(()) } else { Err(Error(ET_MEM_UNKNOWN)) };
    let party = |p: &Party| match p {
        Party::Member(id) => member(*id),
        Party::Key(_) => Ok(()),
    };
    let contract = |id: ContractId| if id < state.next_contract { Ok(()) } else { Err(Error(ET_CTR_UNKNOWN)) };
    let proposal = |id: ProposalId| if id < state.next_proposal { Ok(()) } else { Err(Error(ET_GOV_UNKNOWN_PROPOSAL)) };
    match tx {
        Tx::RegisterGuardians { member: m, guardians, .. } => {
            member(*m)?;
            guardians.iter().try_for_each(|&g| member(g))
        }
        Tx::RotateRequest { member: m, .. }
        | Tx::RotateVeto { member: m }
        | Tx::RotateFinalize { member: m }
        | Tx::SetConsensusKey { member: m, .. }
        | Tx::Exit { member: m }
        | Tx::DeclareSeed { member: m, .. }
        | Tx::ForfeitBonds { member: m }
        | Tx::Stay { member: m } => member(*m),
        Tx::ListBeneficiaries { supporter, entries } => {
            member(*supporter)?;
            entries.iter().try_for_each(|&(b, _)| member(b))
        }
        Tx::Sale { seller, buyer, arb, .. } => {
            party(seller)?;
            party(buyer)?;
            arb.iter().flat_map(|a| a.arbiters.iter()).try_for_each(|&a| member(a))
        }
        Tx::Extend { contract: c, .. } | Tx::MarkExpired { contract: c } => contract(*c),
        Tx::ArbAttest { contract: c, arbiter, .. } => {
            contract(*c)?;
            member(*arbiter)
        }
        Tx::Propose { author, kind } => {
            member(*author)?;
            match kind {
                ProposalKind::Suspend { member: m }
                | ProposalKind::Unsuspend { member: m }
                | ProposalKind::ValidatorPower { member: m, .. } => member(*m),
                _ => Ok(()),
            }
        }
        Tx::Assent { member: m, proposal: p } => {
            member(*m)?;
            proposal(*p)
        }
        Tx::Withdraw { author, proposal: p } => {
            member(*author)?;
            proposal(*p)
        }
        Tx::CorridorSend { sender, .. } => member(*sender),
        Tx::CorridorMirror { seller, .. } => party(seller),
        Tx::CorridorRefuse { .. }
        | Tx::CorridorSettle { .. }
        | Tx::CorridorSetUpdate { .. }
        | Tx::CorridorPartnerUnit { .. }
        | Tx::CorridorForward { .. } => Ok(()),
    }
}

/// What `bond_gate` actually charged, so an envelope that turns out to have
/// authorised nothing can be un-charged EXACTLY rather than approximately —
/// and so a refused free class can be told apart from a refused priced one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Charged {
    /// A zero-priced class: the gate charged nothing and asked nobody to pay.
    Free,
    /// One slot of this member's free allowance.
    Allowance(MemberId),
    /// The one self-act this member's seat paid for.
    Slot(MemberId),
    /// This much of this member's headroom, encumbered until `release_at`.
    Bond { payer: MemberId, release_at: u64, amount: u64 },
    /// Nothing, for a seat drawn on a buyer of the seller (`Due::Drawn`): the
    /// seat prices the write, and a refusal is priced as a free class's is.
    Drawn,
}

/// Undo one `bond_gate` charge. The release epoch is carried rather than
/// recomputed, because a bond is keyed by the epoch it returns in and nothing
/// guarantees the caller is still reading the same clock.
fn refund(state: &mut State, charged: Charged) {
    match charged {
        Charged::Free | Charged::Drawn => {}
        Charged::Allowance(payer) => {
            if let Some(m) = state.members.get_mut(&payer) {
                m.bond_free_used = m.bond_free_used.saturating_sub(1);
            }
        }
        Charged::Slot(payer) => {
            if let Some(m) = state.members.get_mut(&payer) {
                m.seat_slot = true;
            }
        }
        Charged::Bond { payer, release_at, amount } => {
            if let Some(m) = state.members.get_mut(&payer) {
                if let Some(v) = m.bonds.get_mut(&release_at) {
                    *v = v.saturating_sub(amount);
                    if *v == 0 {
                        m.bonds.remove(&release_at);
                    }
                }
            }
        }
    }
}

/// `sponsor` is the member whose seat reach the gate charged, for the one
/// transition class that can seat a row. `None` everywhere else — and a `None`
/// reaching `seat` with a fresh party to write is a refusal, not a free row.
/// `not_after_epoch` is the envelope's window, which an offline purchase's
/// terms bound (`sale::count::screen`).
fn dispatch(state: &mut State, tx: Tx, signers: &[Key], sponsor: Option<Sponsor>, not_after_epoch: u64) -> Res<()> {
    match tx {
        Tx::RegisterGuardians { member, guardians, threshold, veto_window_epochs } => {
            register_guardians(state, member, guardians, threshold, veto_window_epochs, signers)
        }
        Tx::RotateRequest { member, new_keys } => rotate_request(state, member, new_keys, signers),
        Tx::RotateVeto { member } => rotate_veto(state, member, signers),
        Tx::RotateFinalize { member } => rotate_finalize(state, member),
        Tx::SetConsensusKey { member, key, proof } => set_consensus_key(state, member, key, &proof, signers),
        Tx::DeclareSeed { member, seed } => declare_seed(state, member, seed, signers),
        Tx::Extend { contract, new_maturity_epoch } => extend(state, contract, new_maturity_epoch, signers),
        Tx::MarkExpired { contract } => mark_expired(state, contract),
        Tx::ListBeneficiaries { supporter, entries } => list_beneficiaries(state, supporter, entries, signers),
        Tx::Sale { seller, buyer, amount, maturity_epochs, arb, offline } => crate::sale::sale(
            state,
            seller,
            buyer,
            amount,
            maturity_epochs,
            arb,
            offline,
            not_after_epoch,
            signers,
            sponsor,
        ),
        Tx::ArbAttest { contract, arbiter, amount } => arb_attest(state, contract, arbiter, amount, signers),
        Tx::Exit { member } => exit(state, member, signers),
        Tx::Propose { author, kind } => propose(state, author, kind, signers),
        Tx::Assent { member, proposal } => assent(state, member, proposal, signers),
        Tx::Withdraw { author, proposal } => withdraw(state, author, proposal, signers),
        Tx::ForfeitBonds { member } => forfeit_bonds(state, member),
        Tx::CorridorSend { sender, partner, beneficiary, amount, maturity_epochs, route } => {
            crate::corridor::send(state, sender, &partner, beneficiary, amount, maturity_epochs, &route, signers)
        }
        Tx::CorridorMirror { partner, n, evidence, seller, maturity_epochs, rate_ppb } => {
            crate::corridor::mirror(state, &partner, n, &evidence, seller, maturity_epochs, rate_ppb, signers, sponsor)
        }
        Tx::CorridorRefuse { partner, evidence } => crate::corridor::refuse(state, &partner, &evidence),
        Tx::CorridorSettle { partner, evidence } => crate::corridor::settle(state, &partner, &evidence),
        Tx::CorridorForward { partner, n, evidence } => crate::corridor::forward(state, &partner, n, &evidence),
        Tx::CorridorSetUpdate { partner, evidence } => crate::corridor::set_update(state, &partner, &evidence),
        Tx::CorridorPartnerUnit { partner, evidence } => crate::corridor::partner_unit(state, &partner, &evidence),
        Tx::Stay { member } => stay(state, member, signers),
    }
}

/// A party to a trade, resolved against current state but not yet written.
///
/// The two-step — resolve, validate everything, THEN seat — is what keeps the
/// rule honest. `dispatch` has no rollback, so a party seated at the moment it
/// was resolved would leave an account row behind every `Sale` that then
/// failed on its amount, its maturity or its arbitration terms. A row must
/// appear only alongside a write that somebody paid for AND that succeeded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Resolved {
    /// An account that already exists.
    Existing(MemberId),
    /// A key with no account yet: `seat` gives it one.
    Fresh(Key),
}

/// Resolve a named party without writing anything.
///
/// A key that already belongs to somebody resolves to them, so naming a key is
/// never a way to displace an existing account — which is also why an id and a
/// key are interchangeable for a member who has one. A key that belongs to
/// nobody must have SIGNED: that is the same key-control proof `OpenAccount`
/// took, arriving through the signature a `Sale` already requires
/// from both sides, so nothing about consent has been relaxed to get here.
///
/// A key sitting in a member's `pending_rotation` is spoken for and is refused
/// rather than seated. `key_is_claimed` is the check that sees it: seating one
/// would leave a single key in two members' `keys` after the rotation
/// finalized, one of them unresolvable by `member_of_key` for the rest of its
/// life.
pub(crate) fn resolve(state: &State, party: &Party, signers: &[Key]) -> Res<Resolved> {
    match party {
        Party::Member(id) => {
            member(state, *id)?;
            Ok(Resolved::Existing(*id))
        }
        // The signature before the claim: a key parked in a rotation or
        // registered as a consensus key is answered by `whois` to nobody, so
        // only the key's holder may learn from a refusal that it is spoken for.
        Party::Key(k) => match state.member_of_key(k) {
            Some(id) => Ok(Resolved::Existing(id)),
            None if !signers.contains(k) => Err(Error(ET_MEM_NOT_SIGNER)),
            None if key_is_claimed(state, k) => Err(Error(ET_ADM_DUP_KEY)),
            None => Ok(Resolved::Fresh(*k)),
        },
    }
}

/// Give a trade's two resolved parties their ids, creating an account for each
/// that this trade is the first of. Call only once the transition can no longer
/// be refused.
///
/// Creation is still not an admission and still grants nothing: the account has
/// no incident stakes, hence a capacity of zero, hence can owe nothing the
/// community covers. What it costs is the sponsor's — one seat unit of
/// their reach on the write layer, taken HERE, where the row is written, and
/// nowhere else, so a refused trade seats nobody and holds nothing.
///
/// **The reservation comes first.** The gate asked `can_seat_minor` on this
/// same state, and it asked the same SEQUENCE of holds this takes — one
/// reservation per row on the residual the previous one left, never one flow
/// of two units, which a maximum flow could route where two holds cannot — so
/// the `None` branch is unreachable, and is kept because a gate and a write
/// that disagree must refuse rather than write an unpriced row.
/// `tests/seats.rs` holds the two equal over a sweep of shapes, the branching
/// one included.
/// Whose reach a seat this transition takes is held on — the member the
/// gate billed, or a buyer of `drawn_for`, the seller, where nobody who signed
/// had any (`Due::Drawn`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Sponsor {
    pub id: MemberId,
    pub drawn_for: Option<MemberId>,
}

pub(crate) fn seat_pair(
    state: &mut State,
    first: Resolved,
    second: Resolved,
    sponsor: Option<Sponsor>,
) -> Res<(MemberId, MemberId)> {
    // Both reservations before either row, for the reason the two-step above
    // exists one level up: `dispatch` has no rollback, so seating one party and
    // then finding the second unaffordable would leave a row behind a
    // transaction that failed — and a seat spent on it.
    let mut held = Vec::new();
    for party in [first, second] {
        if matches!(party, Resolved::Fresh(_)) {
            let Some(sponsor) = sponsor else { return Err(Error(ET_BOND_NO_PAYER)) };
            match state.reserve_seat(sponsor.id) {
                Some(h) => held.push((sponsor, h)),
                None => {
                    // Give back what this call took, and only that: the seats
                    // already standing are other rows' and are never released.
                    for (_, h) in &held {
                        state.release_seat(h);
                    }
                    return Err(Error(ET_BOND_SEAT_UNBACKED));
                }
            }
        }
    }
    let mut taken = held.into_iter();
    let mut write = |state: &mut State, party: Resolved| match party {
        Resolved::Existing(id) => id,
        Resolved::Fresh(k) => {
            let (sponsor, held) = taken.next().expect("one reservation per fresh party, taken above");
            let id = state.new_account(vec![k]);
            let row = state.members.get_mut(&id).expect("the row `new_account` just wrote");
            // Who stands behind its first purchase is the purchase's to say
            // (`sale::purchase`), once both rows have ids.
            row.seat = Some(Seat { sponsor: sponsor.id, held, drawn_for: sponsor.drawn_for, stood: None });
            // One self-act the seat paid for, so the newcomer registers
            // guardians once without a co-signer. Bounded by seats — a stock.
            row.seat_slot = true;
            // A seat drawn on a buyer of the seller is recorded on the buyer,
            // which is what bounds it: one live seat per (seller, buyer).
            if let Some(seller) = sponsor.drawn_for {
                if let Some(b) = state.members.get_mut(&sponsor.id) {
                    b.drawn.insert(seller, id);
                }
            }
            id
        }
    };
    let a = write(state, first);
    let b = write(state, second);
    Ok((a, b))
}

/// Ceiling on the keys one account may claim.
///
/// Not a security bound — Sybil resistance is arithmetic, not a quota (see
/// `State::capacity_of`) — but a storage one, and this is the only
/// path that can grow a key list at all: an account is born from `seat` holding
/// exactly one key, and `RotateRequest` is the one transition that writes
/// another.
///
/// **It has to be enforced on the transition that writes an arbitrary
/// vector**, which is this one. A bound checked anywhere else leaves
/// `rotate_request` free to put 100,000 keys into `pending_rotation` and then
/// into `key_index` for a headroom spend of ZERO, because the guardians' free
/// allowance covers the one bond — a bond is charged per transaction and says
/// nothing about the size of its payload.
pub const MAX_KEYS_PER_ACCOUNT: usize = 8;

/// Forfeit the encumbered bonds of a member in sustained exhaustion.
///
/// Permissionless and state-checked, like `MarkExpired`: no signature is
/// required and no discretion exists, so the sanction can neither be forged
/// against a member who never saturated the gate nor suppressed by whoever
/// would otherwise have had to call for it.
///
/// The forfeited amount moves to `forfeit_reserve` rather than to any party,
/// so nobody is owed it and no position anywhere improves at the moment of
/// forfeiture — which is precisely why the mechanism collects no rent.
///
/// **What it is worth, decided: the encumbrance never comes back.**
/// `forfeit_reserve` was the loss pool's first-loss layer, and when the pool was
/// retired (§Recourse) it became a number nothing read — while this function handed
/// the headroom straight back with `m.bonds.clear()`, so the "penalty" was a
/// release. Measured: an abuser forfeited 2500, its headroom went 0 → 2231, and
/// it immediately wrote 22 more transitions.
///
/// `bond_headroom` now subtracts `forfeit_reserve`, which gives the field a
/// consumer again and makes the sanction enforceable by arithmetic: a
/// reservation that never returns. The bonds themselves are still cleared here,
/// because carrying them in `bonds` would put them back on the release schedule
/// they are being taken off — the amount moves from a dated encumbrance to an
/// undated one. Nothing is minted, so `prop:no-rent` holds, and the way back is
/// the model's own: earn more standing and `conferrable` grows past it.
fn forfeit_bonds(state: &mut State, target: MemberId) -> Res<()> {
    // One refusal for both conditions: the crank is permissionless, so two
    // codes answered anybody two facts about a member's bonds that every view
    // serves only to the member and to validators.
    let m = member(state, target)?;
    let held = m.bond_enc();
    if m.bond_saturated_epochs < state.params.bond_forfeit_epochs || held <= state.params.dust_minor() {
        return Err(Error(ET_BOND_NOT_FORFEITABLE));
    }
    {
        let m = member_mut(state, target)?;
        m.bonds.clear();
        // The counter resets with the forfeiture: the sanction is once per
        // sustained episode, not once per epoch for as long as the episode
        // lasts. Without this reset a single saturated member could be
        // forfeited repeatedly on every subsequent block.
        m.bond_saturated_epochs = 0;
        m.bond_denied_this_epoch = false;
    }
    *state.forfeit_reserve.entry(target).or_insert(0) += held;
    Ok(())
}
