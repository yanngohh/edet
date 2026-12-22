//! Governance: the weight of an assent, the proposals and their guards, and
//! the enactment once a proposal stands.

use edet_kernel::constants as k;

use crate::errors::*;
use crate::state::State;
use crate::types::*;

use super::helpers::{horizon, member, member_mut, require_signed};

// ------------------------------------------------------------- governance --

/// **How a seed member's vote is read on one bar**: `State::live_seed_minor`,
/// the live roll, or `State::levy_live_seed_minor`, the same with silence set
/// aside. Every bar is one computation over one of the two (`roll_on`,
/// `governance_mass`, `threshold_on`), so the two readings differ in the
/// weight and nowhere else.
type Weight = fn(&State, MemberId) -> u64;

/// The roll a bar is counted in: `Σ weight` over the seed members.
/// `roll_on(state, State::live_seed_minor)` is `State::live_external_minor`.
fn roll_on(state: &State, weight: Weight) -> u64 {
    state
        .seed_members
        .keys()
        .fold(0u64, |s, &id| s.saturating_add(weight(state, id)))
}

/// The share of the community's **external seed** that has assented (§Governance):
///
/// ```text
///     Σ weight of the assenters
///     ──────────────────────────────────
///          Σ weight
/// ```
///
/// where a seed member's weight on the live roll is its declaration less the
/// levy debt it has left unpaid more than `k::LEVY_FRANCHISE_TERMS` terms past
/// its date, and nothing while its vote has lapsed for silence
/// (`State::live_seed_minor`); with silence set aside it is the same without
/// the lapse (`State::levy_live_seed_minor`).
///
/// **The ceremony governs.** External seed is what arrived through genesis
/// or through a §Governance amendment the community endorsed — a commitment by
/// somebody with something to lose outside the ledger. It is the only quantity
/// in this model that a signature cannot manufacture, which is the whole of
/// §Security applied to votes instead of to credit. Free keys are mute, internal
/// declarations are mute, and the electorate grows by exactly the door that
/// already exists for growing the seed.
///
/// **This replaced a cut, and the cut was capturable and wrong in two
/// independent ways** (§Governance). It read
/// `capacity(assenters) + Σ seed the assenters declared` over the declared
/// total, and:
///
/// - Every declared seed entered the numerator TWICE at face value — as a
///   source arc feeding the tail's capacity, and as the tail's own seed — so
///   a chain of accomplices, each fake-backed by all the previous ones and each
///   declaring the maximum, doubled the tail's weight per link while the
///   coalition's real capacity never moved. Measured: against a 15,000 seed,
///   one honest 300 trade and seven accomplices put 9,600 + 9,600 over a
///   declared 34,200 — 0.56, and the tail alone took the validator set.
/// - A cut hands full weight to whoever the seed REACHES rather than to
///   whoever put it up. Measured: one founder declaring the whole 2500 and
///   backing one member for all of it has capacity 0 and the member they
///   backed enacts alone. That is not a capture, it is the measure meaning
///   the wrong thing, and it is why no capacity-based weight was salvageable
///   for any tier.
///
/// **One measure, every kind.** One proposal was to split — the
/// constitutional kinds on the seed, the "advisory" constants left on the cut
/// — and that split does not survive contact with `ParamKey`. `StakeDecay` at
/// either end of its safe range is a credit freeze, `BondFraction` at its
/// ceiling is censorship by arithmetic, and `SeedRate` governs the franchise
/// itself now that the seed is the electorate. What was left as genuinely
/// advisory was one key. A second weight for one key would install "one act,
/// two code paths, opposite rules" — this model's most expensive shape — by
/// design, and would keep alive a measure the scene above shows to be wrong.
///
/// **What members keep** is the proposal: `propose` still asks only for the
/// establishment floor, so any member with something to lose can put a change
/// on the record. Members propose; the ceremony enacts.
///
/// Both operands are integer minor units, so the ratio is exact on both sides
/// of the comparison — the old form divided an `f64` capacity by a converted
/// total, which is the `f64`/minor boundary the halts were at.
fn governance_mass(state: &State, assenting: &[MemberId], weight: Weight) -> f64 {
    // **One weight, on both sides**: a seed member's declaration less the
    // levy debt it has left unpaid past its franchise terms, so a defaulted
    // founder neither carries a vote nor stands in the base every other vote
    // is counted against.
    let external = roll_on(state, weight);
    if external == 0 {
        // A community with no external seed has no denominator, and no
        // proposal of any kind can be enacted — including the amendment that
        // would give it one. Zero is absorbing here exactly as it is for
        // credit (§Adoption), and for the same reason: a repeatable ceremony still
        // needs a seed to be a fraction OF.
        return 0.0;
    }
    // Deduplicated because `assent` appends the caller to the recorded set
    // without first checking whether they are already in it, so a re-assent
    // would otherwise vote twice.
    let voters: std::collections::BTreeSet<MemberId> = assenting.iter().copied().collect();
    let mine: u64 = voters.iter().fold(0u64, |s, &id| s.saturating_add(weight(state, id)));
    mine as f64 / external as f64
}

/// Who may propose or assent a kind: an active member — and, for `Unsuspend`
/// alone, a suspended one.
///
/// Suspension silences a voter without removing their weight from the seed,
/// so a coalition holding the ordinary bar could suspend everyone else,
/// withdraw, and leave an electorate in which nothing could ever be enacted
/// again — no reinstatement, no amendment, no parameter. The paper's
/// argument that a constant is recoverable through its door assumes the
/// electorate survives its own sanctions. Letting the sanctioned propose and
/// vote on reinstatement, and on nothing else, undoes the deadlock without
/// moving anybody's weight: a majority of the seed cannot be held suspended,
/// which is what a majority of the seed means, and a minority still cannot
/// reinstate itself.
fn may_govern(state: &State, id: MemberId, kind: &ProposalKind) -> Res<()> {
    match (member(state, id)?.status, kind) {
        (MemberStatus::Active, _) | (MemberStatus::Suspended, ProposalKind::Unsuspend { .. }) => Ok(()),
        _ => Err(Error(ET_MEM_NOT_ACTIVE)),
    }
}

/// Would a unit — the bond's or the seat's — still be at least one minor unit
/// under these values?
///
/// Zero is absorbing everywhere else in the ledger and here it would open: a
/// bond unit that rounds to nothing makes every bonded class free, and a seat
/// unit that does makes every seat free (`can_seat_minor` answers yes to any
/// count when the unit is zero). It takes about a hundredfold of cumulative
/// downward re-denomination with a fraction at its floor, and the
/// constitutional table cannot see it coming because it is written in genesis
/// units. So the acts that move either unit — its own fraction and a
/// re-denomination — are refused at the value that would kill it.
fn unit_survives(fraction: f64, v_base: f64) -> bool {
    State::to_minor(fraction * v_base) >= 1
}

/// Would both units survive a re-denomination by `pi`?
fn units_survive(state: &State, pi: f64) -> bool {
    let v_base = state.params.v_base * pi;
    unit_survives(state.params.bond_fraction, v_base) && unit_survives(state.params.seat_fraction, v_base)
}

/// Would a `BondFraction` or a `SeatFraction` of `value` leave its unit at a
/// minor unit or more? Any other key passes.
fn fraction_survives(state: &State, key: ParamKey, value: f64) -> bool {
    match key {
        ParamKey::BondFraction | ParamKey::SeatFraction => unit_survives(value, state.params.v_base),
        _ => true,
    }
}

/// Would a `StakeDecay` of `value` move the ratio in force by no more than
/// `STAKE_DECAY_STEP` per thousand?
///
/// **Decay is the one dial whose damage outlives the vote that undoes it.**
/// An edge it takes to nothing is dropped (`flow::decay`), and a dropped edge
/// is standing gone, not paused: at the floor of the range a backing of 1,000
/// is 42 thirty epochs later, and the cooldown keeps the vote moving it back
/// closed until nothing is left to restore. One step an enactment keeps every
/// value the ratio passes through undoable by the same door. Read against the
/// ratio the ledger decays with (`Params::decay_ratio`), so the step is from
/// what is in force and not from a value the range clamps.
fn decay_step_holds(state: &State, value: f64) -> bool {
    let (in_force, _) = state.params.decay_ratio();
    (value - in_force as f64).abs() <= k::STAKE_DECAY_STEP as f64
}

/// Would a `CoverHorizon`, a `BondFraction`, a `SeatFraction`, a
/// `StakeFraction`, a `CoverWindow` or a `FadeTerms` of `value` stay within
/// one step of the value in force — a factor of `k::DIAL_STEP_FACTOR` either
/// way for the first five, at most
/// `k::FADE_TERMS_STEP` terms for the window? `RiskK` moves freely because
/// it is advisory, read by no consensus rule, and `SeedRate` because it is
/// itself the bound on compounding, every amendment it admits carried by two
/// thirds of the seed. `PassLife` moves freely inside its range, one to
/// `k::MAX_PASS_LIFE_EPOCHS` epochs: a pass states its own end, so a vote
/// reaches only passes issued after it, and no rule of the ledger reads the
/// dial. `SealAmounts` is a switch, carried at two thirds instead
/// (`adoption_threshold`). `StakeDecay` steps on its own code
/// (`decay_step_holds`).
///
/// **Each of these reaches every member from the block that enacts it**: the
/// horizon dates every purchase's cover, the bond prices every write, the
/// seat unit every row a sponsor can bring in, the cover window every offline
/// purchase in flight, the fade window every listing's next part. Moved to
/// the end of its range in one vote, a dial is a freeze enacted as a
/// parameter — a horizon cut from a year to a month leaves
/// every producer's season to the seller's own signature — while the
/// cooldown keeps the vote moving it back closed for a season. One step an
/// enactment keeps every value a dial passes through one the next vote can
/// undo. Read against the value in force clamped as the ledger reads it, with
/// a relative margin of one part in a billion, so a walk of whole steps,
/// which a decimal step cannot land on exactly in binary, is never refused at
/// its own step.
fn dial_step_holds(state: &State, key: ParamKey, value: f64) -> bool {
    let p = &state.params;
    let clamp = |v: f64, lo: f64, hi: f64| if v.is_finite() { v.clamp(lo, hi) } else { lo };
    let (lo, hi) = crate::params::Params::safe_range(key);
    let margin = 1.0 + 1e-9;
    let within_factor = |in_force: f64| {
        let f = k::DIAL_STEP_FACTOR;
        value <= in_force * f * margin && value * f * margin >= in_force
    };
    match key {
        ParamKey::CoverHorizon => {
            let lo = lo.max(p.min_maturity_epochs as f64).min(hi);
            within_factor(clamp(p.cover_horizon, lo, hi))
        }
        ParamKey::BondFraction => within_factor(clamp(p.bond_fraction, lo, hi)),
        ParamKey::SeatFraction => within_factor(clamp(p.seat_fraction, lo, hi)),
        ParamKey::StakeFraction => within_factor(clamp(p.stake_fraction, lo, hi)),
        ParamKey::CoverWindow => within_factor(clamp(p.cover_window, lo, hi)),
        ParamKey::FadeTerms => (value - clamp(p.fade_terms, lo, hi)).abs() <= k::FADE_TERMS_STEP * margin,
        _ => true,
    }
}

pub(super) fn propose(state: &mut State, author: MemberId, kind: ProposalKind, signers: &[Key]) -> Res<()> {
    require_signed(state, author, signers)?;
    may_govern(state, author, &kind)?;
    // **The establishment floor is the write surface's own "has something to
    // lose" test** (`bond::has_something_to_lose`): the seed's reach, your own
    // declared seed included, or the negative debt you hold, at the
    // establishment floor. A pure seller holding what its sales were paid can
    // write, so it can propose; read on `conferrable` instead, it could do
    // the one and not the other. Free keys are excluded by arithmetic rather
    // than by a quota — the same mechanism that excludes them from credit —
    // because a proposal from an account nobody backs is a free signature,
    // and free signatures decide nothing here. Whether the author's status
    // admits the kind is `may_govern`'s question, asked above.
    //
    // A seed amendment is the one exemption, and it is exactly the case the
    // floor would otherwise close on: §Standing names members who bring backing from
    // OUTSIDE as *the* growth path, and such a member has nothing on-ledger to
    // be established by — a co-op founding on the ledger in year three has
    // precisely zero. Nothing is granted by proposing, so the exemption grants
    // nothing either: it takes Θ of the external seed to enact, and the write
    // itself is still bonded, which means a newcomer's amendment is co-signed
    // and paid for by an established member — the same cost §Recourse already names
    // for a newcomer's first trade, and the same shape.
    if !matches!(kind, ProposalKind::SeedAmendment { .. }) && !crate::bond::has_something_to_lose(state, author) {
        return Err(Error(ET_GOV_NOT_ESTABLISHED));
    }
    match &kind {
        ProposalKind::ParamChange { key, value } => {
            let (lo, hi) = crate::params::Params::safe_range(*key);
            if !(*value >= lo && *value <= hi) {
                return Err(Error(ET_GOV_OUT_OF_RANGE));
            }
            if !fraction_survives(state, *key, *value) {
                return Err(Error(ET_GOV_OUT_OF_RANGE));
            }
            // A horizon inside the chain's term covers no purchase at all: a
            // credit freeze enacted as a term.
            if *key == ParamKey::CoverHorizon && *value < state.params.min_maturity_epochs as f64 {
                return Err(Error(ET_GOV_OUT_OF_RANGE));
            }
            if *key == ParamKey::StakeDecay && !decay_step_holds(state, *value) {
                return Err(Error(ET_GOV_STEP));
            }
            if !dial_step_holds(state, *key, *value) {
                return Err(Error(ET_GOV_DIAL_STEP));
            }
        }
        ProposalKind::Redenominate { num, den } => {
            if *num == 0 || *den == 0 {
                return Err(Error(ET_GOV_BAND));
            }
            // **One IEEE division and two comparisons**: the band's edges are
            // the factors `e^-0.5` and `e^0.5` written down to the double
            // (`k::REDENOM_BAND_LO`, `REDENOM_BAND_HI`), so no transcendental
            // runs on the commit path, where every replica's `log` would have
            // to round alike.
            let pi = *num as f64 / *den as f64;
            if !(k::REDENOM_BAND_LO..=k::REDENOM_BAND_HI).contains(&pi) {
                return Err(Error(ET_GOV_BAND));
            }
            if !units_survive(state, pi) {
                return Err(Error(ET_GOV_BAND));
            }
            // And the other end of what the ledger can carry: a debtor's
            // book, scaled, must still count in the `u64` the cache is, and
            // so must every seed and the roll they sum to.
            if !state.book_survives(pi) || !state.seeds_survive(pi) {
                return Err(Error(ET_GOV_BAND));
            }
            // And every open corridor's rate, which scales with the unit: one
            // floored to nothing would mirror nothing for ever.
            if !state.rates_survive(pi) {
                return Err(Error(ET_GOV_BAND));
            }
        }
        ProposalKind::Suspend { member: m } | ProposalKind::Unsuspend { member: m } => {
            member(state, *m)?;
            // A sanction on a row nobody signs for sanctions nobody.
            crate::corridor::refuse_row(state, *m)?;
        }
        ProposalKind::OpenCorridor { .. }
        | ProposalKind::CloseCorridor { .. }
        | ProposalKind::RepointCorridor { .. }
        | ProposalKind::CorridorRate { .. }
        | ProposalKind::CorridorForwards { .. } => {
            crate::corridor::check_kind(state, &kind, false)?;
        }
        ProposalKind::ValidatorPower { member: m, power } => {
            crate::corridor::refuse_row(state, *m)?;
            // Consensus sums the set's powers into one `u64`
            // (`engine_context::total_voting_power`), so an unbounded power is
            // not just a governance concern: a large enough value plus any
            // second validator overflows that sum — a panic on every node in
            // debug, and in release a WRAP to a small total, against which a
            // single vote satisfies quorum. Bounded per validator, and the
            // whole set re-checked below, so no reachable set can overflow.
            if *power > k::MAX_VALIDATOR_POWER {
                return Err(Error(ET_VAL_POWER_TOO_HIGH));
            }
            if *power > 0 {
                match member(state, *m)?.status {
                    MemberStatus::Active => {}
                    _ => return Err(Error(ET_VAL_NOT_ELIGIBLE)),
                }
                // The operator has to have registered a consensus key before
                // the community can vote them power: a validator whose signing
                // key the ledger cannot name is one no certificate verifies
                // against. Re-checked at enactment for the same reason the
                // power ceiling is — the set has moved since.
                if member(state, *m)?.consensus_key.is_none() {
                    return Err(Error(ET_VAL_NO_CONSENSUS_KEY));
                }
            } else {
                member(state, *m)?;
            }
        }
        ProposalKind::SeedAmendment { amount } => {
            // The static half, and whether the amendment could enact in any
            // epoch at all (`seed::admissible`): what an epoch has LEFT is
            // spent by other amendments and returns at the boundary, so that
            // is decided where the amendment enacts, but an amendment above
            // what an epoch may admit at all would gather assents it can
            // never turn into a seed.
            if *amount <= 0.0 || !State::amount_representable(*amount) || State::to_minor(*amount) == 0 {
                return Err(Error(ET_CTR_BAD_AMOUNT));
            }
            crate::seed::admissible(state, *amount)?;
        }
    }
    let id = state.next_proposal;
    state.next_proposal += 1;
    state.proposals.insert(
        id,
        Proposal {
            id,
            kind,
            author,
            assents: Default::default(),
            enacted: false,
            opened_epoch: state.epoch,
            waits_from: None,
        },
    );
    Ok(())
}

/// The share of the external seed this proposal needs, which is not one number.
///
/// **A change to who ORDERS the ledger or who VOTES takes two thirds;
/// everything else takes a half.** At one threshold for every kind, whoever
/// holds half the seed can remove every other validator down to the ledger's
/// floor and suspend anyone who objects, alone and in one epoch. A parameter
/// moved too far is moved back through the same door — every value inside a
/// constitutional range is one the ledger keeps working at — while a validator
/// set is not recoverable that way, because the coalition holding it decides
/// which blocks exist, including the ones that would undo it.
///
/// **A seed amendment is in the higher class because it moves the vote
/// itself.** Assent is weighted by the seed, and an amendment adds seed to its
/// author, so at the ordinary bar a half became two thirds by its own
/// amendments: measured, a coalition at exactly half raised `SeedRate` to its
/// ceiling and passed one amendment an epoch to members holding nothing, held
/// 67.8% after nine epochs, and removed an honest validator at the two-thirds
/// bar (`tests/governance.rs`). The higher bar for the order was one door deep
/// while the lower one could raise the voter's weight past it.
///
/// **The author of a seed amendment abstains; it does not vote no.** The bar
/// is two thirds of the seed OTHER than the author's, `θ · (E − a) / E` of the
/// whole, because the author may not assent (`ET-SED-002`) and a seed counted
/// in the base and never in the numerator is a standing refusal: any seed
/// member holding more than a third could never be raised by anybody — the one
/// institution of a consortium community, and both of two equal founders. It
/// bounded nothing, because the amendment is exempt from the establishment
/// floor, so a row the seed member controls proposes and the seed member
/// assents to it with its own seed: `Σ_A ≥ θ(E − a)` implies `Σ_A + a ≥ θE`,
/// so nothing enacts here that a second row did not already enact with no more
/// of the others' consent. A half still cannot climb: enacting needs the
/// author's side to hold `⅔ + a/3` of the seed. A sole seed member has nobody
/// in its base, and nobody can assent; an author whose every other seed
/// member has lapsed is in the same case until one of them signs
/// (`standing`). The share is read off state at each assent, like the
/// suspension below (`a_seed_member_above_a_third_is_raised_by_two_thirds_of_the_rest`,
/// `the_authors_abstention_enacts_nothing_a_second_row_would_not`).
///
/// **The visibility policy is in the higher class**: every other constant
/// moved too far is moved back by the same door, while an amount once unsealed
/// has been seen and no vote unsees it.
///
/// **Suspension is in the higher class exactly when its target holds voting
/// power**, and that has to be read off the state rather than off the kind:
/// `Suspend` removes a validator (`enact`'s own `MIN_VALIDATORS` check is
/// there because it does), so a rule keyed on the kind alone would leave the
/// same door open one name over. The reading is a pure function of committed
/// state, so every node agrees on which bar applies; a target who gains or
/// loses power while a proposal is open moves the bar with them, which is the
/// bar tracking what the act would actually do.
///
/// This is the bar on the live roll; `threshold_on` reads it on either.
pub fn adoption_threshold(state: &State, author: MemberId, kind: &ProposalKind) -> f64 {
    threshold_on(state, author, kind, State::live_seed_minor)
}

/// `adoption_threshold` on the roll `weight` reads: the amendment's base and
/// its author's abstention are read on the same weight as the mass it is
/// compared with.
fn threshold_on(state: &State, author: MemberId, kind: &ProposalKind, weight: Weight) -> f64 {
    let touches_the_order = match kind {
        // Who may speak for the ledger to another one is as much the order as
        // who validates it. The rate a corridor pays at is not: a dial a step
        // at a time, moved back by the same door, so it takes a half.
        ProposalKind::CorridorRate { .. } | ProposalKind::CorridorForwards { .. } => false,
        ProposalKind::ValidatorPower { .. }
        | ProposalKind::OpenCorridor { .. }
        | ProposalKind::CloseCorridor { .. }
        | ProposalKind::RepointCorridor { .. } => true,
        ProposalKind::SeedAmendment { .. } => {
            let external = roll_on(state, weight);
            let own = weight(state, author);
            if external == 0 {
                return state.params.theta_adopt_validator;
            }
            // Exact at `own == 0`: `external / external` is 1.0, so an author
            // holding nothing is held to θ to the last bit, as before.
            return state.params.theta_adopt_validator * (external.saturating_sub(own) as f64 / external as f64);
        }
        ProposalKind::Suspend { member } | ProposalKind::Unsuspend { member } => state.validators.contains_key(member),
        // **Unsealing cannot be voted back.** Every other dial moved too far
        // is moved back by the same door, and that is what lets it sit at the
        // ordinary bar; an amount once served in the clear has been seen, and
        // sealing it again unsees nothing. So the visibility policy is in the
        // class whose acts are not recoverable — in either direction, since
        // the vote that seals is the one a later unsealing would undo.
        ProposalKind::ParamChange { key: ParamKey::SealAmounts, .. } => true,
        _ => false,
    };
    if touches_the_order {
        state.params.theta_adopt_validator
    } else {
        state.params.theta_adopt
    }
}

/// The author takes back a proposal that is still open.
///
/// Every refusal is before the write, as everywhere here. An enacted proposal
/// answers as an unknown one, as `assent` does for it: it is a record. The
/// author is the one who signed the proposal, so `may_govern` asks of them what
/// it asked when they proposed (a suspended member may only handle an
/// `Unsuspend`).
pub(super) fn withdraw(state: &mut State, author: MemberId, proposal_id: ProposalId, signers: &[Key]) -> Res<()> {
    require_signed(state, author, signers)?;
    let p = state.proposals.get(&proposal_id).ok_or(Error(ET_GOV_UNKNOWN_PROPOSAL))?;
    if p.enacted {
        return Err(Error(ET_GOV_UNKNOWN_PROPOSAL));
    }
    if p.author != author {
        return Err(Error(ET_GOV_NOT_AUTHOR));
    }
    may_govern(state, author, &p.kind)?;
    state.proposals.remove(&proposal_id);
    Ok(())
}

/// **An assent is a signature, so it restores a vote silence lapsed before it
/// is weighed**, decided: the founder signing it is not silent, and a vote
/// counted as if it were would refuse (`ET-GOV-007`) the one act whose purpose
/// is to vote. So the assenter is stamped (`Member.last_signed_epoch`) before
/// the mandate test and every reading after it — its weight, the base it is
/// counted in, an amendment's bar and rate — and the stamp is undone if the
/// assent is refused, since a refused envelope counts for nothing
/// (`a_lapsed_founders_assent_is_the_signature_that_restores_it`).
pub(super) fn assent(state: &mut State, member_id: MemberId, proposal_id: ProposalId, signers: &[Key]) -> Res<()> {
    require_signed(state, member_id, signers)?;
    let before = member(state, member_id)?.last_signed_epoch;
    let epoch = state.epoch;
    if before != epoch {
        member_mut(state, member_id)?.last_signed_epoch = epoch;
    }
    let out = assent_signed(state, member_id, proposal_id);
    if out.is_err() && before != epoch {
        member_mut(state, member_id)?.last_signed_epoch = before;
    }
    out
}

/// `assent`, the assenter stamped as signing at this epoch.
///
/// **An act the live roll carries only by others' silence waits three
/// terms** (`standing`): carried with silence set aside too, the assent
/// enacts it, every guard asked before the first write (`enactment_holds`,
/// `enact`); carried on the live roll alone, the assent is recorded and the
/// proposal's wait starts at this epoch if it has not started, and the
/// boundary enacts it `k::LEVY_FRANCHISE_TERMS` terms on if the live roll
/// still carries it then (`wait_on_silence`); short of the live bar, the
/// assent is recorded. The guards are the enactment's, asked where it
/// enacts: an assent that only starts a wait asks none of them.
fn assent_signed(state: &mut State, member_id: MemberId, proposal_id: ProposalId) -> Res<()> {
    let p = state.proposals.get(&proposal_id).ok_or(Error(ET_GOV_UNKNOWN_PROPOSAL))?;
    may_govern(state, member_id, &p.kind)?;
    if p.enacted {
        return Err(Error(ET_GOV_UNKNOWN_PROPOSAL));
    }
    // The second call refuses. An assent already recorded was admitted again
    // and again — free, and each admission a durable replay id — because the
    // set it inserts into absorbed the duplicate silently.
    if p.assents.contains(&member_id) {
        return Err(Error(ET_GOV_ALREADY_ASSENTED));
    }
    let kind = p.kind.clone();
    let author = p.author;
    // The franchise, and it is the whole of §Governance's answer to the capture:
    // assent weight is a share of the EXTERNAL seed (§Governance), so a member who holds
    // none of it carries none of the vote. Refused rather than recorded at
    // zero, for the same reason the author-conflict below is refused rather
    // than discounted — a vote the ledger shows and does not use is a
    // preference, and ledger state carries what must be ENFORCED.
    //
    // Nothing is lost by it: `propose` still asks only for the establishment
    // floor, so any member with something to lose can put a change on the
    // record. Members propose; the ceremony enacts.
    // A seed member whose levy debt past its franchise terms has taken its
    // whole declaration votes with nothing, and is refused as anybody outside
    // the electorate is (`State::live_seed_minor`). Silence is not read here:
    // this assent is a signature, and the caller stamped it.
    if state.live_seed_minor(member_id) == 0 {
        return Err(Error(ET_GOV_NO_MANDATE));
    }
    // A `SeedAmendment` names no beneficiary because its beneficiary is its
    // author (§Governance), so an author assenting is a member voting on their own
    // seed. Refused rather than silently discounted: a recorded assent that
    // did not count would be a vote the ledger shows and does not use.
    //
    // The exclusion is load-bearing under the governance weight this ledger
    // actually uses, and MORE so since that weight became the external seed
    // (§Governance): an amendment adds external seed to its author, and external
    // seed is now the whole of the vote — so an author assenting their own
    // amendment votes with precisely the quantity the amendment enlarges, and
    // each raise carries the next one more easily. (§Governance's own note that
    // "today's governance formula excludes seed members entirely, which
    // happens to cover it" described a formula this ledger no longer has, and
    // the formula it now has covers it even less.)
    if matches!(kind, ProposalKind::SeedAmendment { .. }) && member_id == author {
        return Err(Error(ET_SEED_CONFLICTED));
    }
    // An assent to an amendment the roll could not admit in any epoch is
    // refused too: the roll may have shrunk since it was proposed, and an
    // assent recorded here would be a vote on something that cannot pass.
    if let ProposalKind::SeedAmendment { amount } = &kind {
        crate::seed::admissible(state, *amount)?;
    }
    // Would this assent carry the proposal, and on which roll? Computed
    // WITHOUT recording it, because the answer decides whether recording is
    // allowed: `apply` has no rollback, so a handler that mutates and then
    // returns `Err` leaves the mutation on the ledger while the transaction is
    // reported failed. Recording first meant a member told their assent had
    // been refused (`ET-GOV-004`) had it banked anyway, and a later assent
    // could enact the change on a support set including one nobody consented
    // to leaving there. Every rejection in this function happens before the
    // first write.
    let assenting: Vec<MemberId> = p.assents.iter().copied().chain(std::iter::once(member_id)).collect();
    let standing = standing(state, author, &kind, &assenting);
    if standing == Standing::Carried {
        enactment_holds(state, author, &kind)?;
    }
    let epoch = state.epoch;
    let p = state.proposals.get_mut(&proposal_id).ok_or(Error(ET_GOV_UNKNOWN_PROPOSAL))?;
    p.assents.insert(member_id);
    if standing == Standing::BySilence && p.waits_from.is_none() {
        p.waits_from = Some(epoch);
    }
    if standing == Standing::Carried {
        enact(state, proposal_id)?;
    }
    Ok(())
}

/// **Where a proposal stands on the roll**, given who assents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Standing {
    /// Short of the live bar.
    Short,
    /// Over the live bar and short of the bar with silence set aside: it
    /// carries only because seed members silent for
    /// `k::FRANCHISE_SILENCE_TERMS` terms vote with nothing.
    BySilence,
    /// Over both bars.
    Carried,
}

/// **Two bars, one computation** (`governance_mass`, `threshold_on`): the
/// live bar, on which a lapsed member votes with nothing and stands in no
/// base, and the bar with silence set aside, on which every seed member
/// counts its declaration less its stale levy debt
/// (`State::levy_live_seed_minor`), in the assent mass, in the roll and in an
/// amendment's base alike.
///
/// **Carried takes both**: the live bar is the one the vote is held to, and
/// the second adds notice, never a door. A proposal can be over the second
/// and short of the first, where an assenter has lapsed since it assented;
/// the lapse says its old assent counts for nothing until it signs again, so
/// that proposal is short.
///
/// **An act the live roll carries has an assent that weighs on it.** The live
/// bar is met by a mass above nothing, never by nothing against a bar of
/// nothing: the author of a seed amendment abstains (`threshold_on`), so when
/// every other seed member has lapsed its bar is zero, and an assent set that
/// holds nobody who votes weighs zero too. The author may not assent its own
/// amendment (`ET-SED-002`), so that assent is another seed member's, and one
/// whose maker has lapsed since is not one. An ordinary act's bar is above
/// zero on any roll that has a seed, so nothing changes for it, and the
/// amendment of a sole seed member, which nobody can assent, is carried by
/// nobody.
pub(super) fn standing(state: &State, author: MemberId, kind: &ProposalKind, assenting: &[MemberId]) -> Standing {
    // **Every bar is strict**: more than half, more than two thirds, as a
    // commit counts and as the recovery's bars do; a tie fails, so two equal
    // seed members never carry an act alone.
    let counted = governance_mass(state, assenting, State::live_seed_minor);
    if counted <= 0.0 || counted <= threshold_on(state, author, kind, State::live_seed_minor) {
        return Standing::Short;
    }
    let aside = governance_mass(state, assenting, State::levy_live_seed_minor)
        > threshold_on(state, author, kind, State::levy_live_seed_minor);
    if aside {
        Standing::Carried
    } else {
        Standing::BySilence
    }
}

/// **Every guard an enactment asks, and none of its writes**, so an assent
/// and the boundary enact through one function and refuse on one: the
/// cooldown, a unit that would round to nothing, the dial steps, the
/// re-denomination band, the amendment's rate, the validator floor and a
/// validator's eligibility, its key and the set's total. Asked where the act
/// enacts, against the values in force there, since the ledger has moved
/// since the proposal was written.
pub(super) fn enactment_holds(state: &State, author: MemberId, kind: &ProposalKind) -> Res<()> {
    let cooling = match kind {
        ProposalKind::ParamChange { key, .. } => state
            .params
            .last_amend_epoch
            .get(key)
            .is_some_and(|&last| state.epoch < horizon(last, state.params.gov_cooldown_epochs)),
        ProposalKind::Redenominate { .. } => state
            .params
            .last_redenom_epoch
            .is_some_and(|last| state.epoch < horizon(last, state.params.gov_cooldown_epochs)),
        // A corridor's rate cools per corridor, as a parameter per key.
        ProposalKind::CorridorRate { partner_chain_id, .. } => state
            .corridors
            .get(partner_chain_id)
            .is_some_and(|c| state.epoch < c.rate_cooldown_until),
        _ => false,
    };
    if cooling {
        return Err(Error(ET_GOV_COOLDOWN));
    }
    match kind {
        // The unit guard again: the values it reads may have moved since the
        // proposal was written. So may the decay in force, which the step is
        // read from.
        ProposalKind::ParamChange { key, value } if !fraction_survives(state, *key, *value) => {
            Err(Error(ET_GOV_OUT_OF_RANGE))
        }
        ProposalKind::ParamChange { key: ParamKey::StakeDecay, value } if !decay_step_holds(state, *value) => {
            Err(Error(ET_GOV_STEP))
        }
        ProposalKind::ParamChange { key, value } if !dial_step_holds(state, *key, *value) => {
            Err(Error(ET_GOV_DIAL_STEP))
        }
        ProposalKind::Redenominate { num, den }
            if !units_survive(state, *num as f64 / *den as f64)
                || !state.book_survives(*num as f64 / *den as f64)
                || !state.seeds_survive(*num as f64 / *den as f64)
                || !state.rates_survive(*num as f64 / *den as f64) =>
        {
            Err(Error(ET_GOV_BAND))
        }
        // The amendment's own admissibility: what this epoch still admits.
        ProposalKind::SeedAmendment { amount } => crate::seed::check(state, author, *amount),
        // Same floor as `exit` and `ValidatorPower { power: 0 }` below, so
        // a refused suspension leaves the member's status untouched too, not
        // just the validator set.
        ProposalKind::Suspend { member: target }
            if state.validators.contains_key(target)
                && (state.validators.len() as u64) <= state.params.min_validators =>
        {
            Err(Error(ET_VAL_LAST_VALIDATOR))
        }
        ProposalKind::ValidatorPower { member: target, power } if *power > 0 => {
            match member(state, *target)?.status {
                MemberStatus::Active => {
                    // Re-checked at enactment, not only at proposal: the set
                    // has moved since, and it is the SET's total that
                    // consensus sums.
                    let others: u64 = state.validators.iter().filter(|(&id, _)| id != *target).map(|(_, &p)| p).sum();
                    if *power > k::MAX_VALIDATOR_POWER || others.checked_add(*power).is_none() {
                        return Err(Error(ET_VAL_POWER_TOO_HIGH));
                    }
                    if member(state, *target)?.consensus_key.is_none() {
                        return Err(Error(ET_VAL_NO_CONSENSUS_KEY));
                    }
                    Ok(())
                }
                _ => Err(Error(ET_VAL_NOT_ELIGIBLE)),
            }
        }
        // `power: 0` is this proposal kind's removal path — the same floor
        // `exit` and `Suspend` enforce.
        ProposalKind::ValidatorPower { member: target, .. }
            if state.validators.contains_key(target)
                && (state.validators.len() as u64) <= state.params.min_validators =>
        {
            Err(Error(ET_VAL_LAST_VALIDATOR))
        }
        ProposalKind::Unsuspend { member: target } | ProposalKind::Suspend { member: target } => {
            crate::corridor::refuse_row(state, *target)
        }
        ProposalKind::OpenCorridor { .. }
        | ProposalKind::CloseCorridor { .. }
        | ProposalKind::RepointCorridor { .. }
        | ProposalKind::CorridorRate { .. }
        | ProposalKind::CorridorForwards { .. } => crate::corridor::check_kind(state, kind, true),
        _ => Ok(()),
    }
}

/// **The enactment's writes**, every guard already asked by
/// `enactment_holds` on this same state: the assent that carries a proposal
/// and the boundary that ends its wait both come here, so the two can never
/// enact a kind differently. Marks it enacted; a wait it had stays on the
/// row as the record that it waited.
pub(super) fn enact(state: &mut State, proposal_id: ProposalId) -> Res<()> {
    let p = state.proposals.get(&proposal_id).ok_or(Error(ET_GOV_UNKNOWN_PROPOSAL))?;
    let (kind, author) = (p.kind.clone(), p.author);
    match kind {
        ProposalKind::ParamChange { key, value } => {
            state.params.set(key, value);
            let epoch = state.epoch;
            state.params.last_amend_epoch.insert(key, epoch);
        }
        ProposalKind::Redenominate { num, den } => {
            let pi = num as f64 / den as f64;
            state.rescale(pi);
            state.params.last_redenom_epoch = Some(state.epoch);
        }
        ProposalKind::Suspend { member: target } => {
            let epoch = state.epoch;
            let mm = member_mut(state, target)?;
            if matches!(mm.status, MemberStatus::Active) {
                mm.status = MemberStatus::Suspended;
                // The epoch a purchase it signed offline is read against
                // (`sale::count::suspended_after_pass`): one under a pass
                // read since is refused, one under an older pass booked as
                // an IOU with no cover.
                mm.suspended_at = Some(epoch);
            }
            state.validators.remove(&target);
        }
        ProposalKind::Unsuspend { member: target } => {
            let epoch = state.epoch;
            let mm = member_mut(state, target)?;
            if mm.status == MemberStatus::Suspended {
                // `Active` is the resting state of every account that has not
                // been suspended or left. There is no ladder to return to.
                mm.status = MemberStatus::Active;
                mm.suspended_at = None;
                // Its silence clock stood still under the sanction
                // (`State::vote_lapses_at`) and restarts here, not at the
                // signature before the suspension.
                mm.last_signed_epoch = epoch;
            }
        }
        ProposalKind::ValidatorPower { member: target, power } => {
            if power > 0 {
                state.validators.insert(target, power);
            } else {
                state.validators.remove(&target);
            }
        }
        ProposalKind::SeedAmendment { amount } => crate::seed::enact(state, author, amount)?,
        ProposalKind::OpenCorridor { partner_chain_id, partner_set, partner_height, partner_unit, forwarding } => {
            crate::corridor::enact_open(state, partner_chain_id, partner_set, partner_height, partner_unit, forwarding)?
        }
        ProposalKind::CloseCorridor { partner_chain_id } => crate::corridor::enact_close(state, &partner_chain_id)?,
        ProposalKind::RepointCorridor {
            partner_chain_id,
            new_chain_id,
            partner_set,
            partner_height,
            partner_unit,
            forwarding,
        } => crate::corridor::enact_repoint(
            state,
            &partner_chain_id,
            new_chain_id,
            partner_set,
            partner_height,
            partner_unit,
            forwarding,
        )?,
        ProposalKind::CorridorRate { partner_chain_id, rate_ppb } => {
            crate::corridor::enact_rate(state, &partner_chain_id, rate_ppb)?
        }
        ProposalKind::CorridorForwards { partner_chain_id, forwarding } => {
            crate::corridor::enact_forwards(state, &partner_chain_id, forwarding)?
        }
    }
    // A wait, if it had one, stays on the row: the record that the act waited
    // on silence, and what its retention is counted from.
    if let Some(p) = state.proposals.get_mut(&proposal_id) {
        p.enacted = true;
    }
    Ok(())
}

/// **The epochs an act carried only by silence waits**:
/// `k::LEVY_FRANCHISE_TERMS` of the chain's terms, the three the levy gives a
/// seed member before its unpaid debt moves its vote. The term is genesis
/// data, so a wait's end is fixed when it starts.
pub fn silence_wait_epochs(state: &State) -> u64 {
    k::LEVY_FRANCHISE_TERMS.saturating_mul(state.params.min_maturity_epochs)
}

/// **The epoch a waiting proposal takes effect if the live roll still carries
/// it then**: `waits_from` plus `silence_wait_epochs`. `None` for one that
/// waits for nothing.
pub fn takes_effect_at(state: &State, p: &Proposal) -> Option<u64> {
    if p.enacted {
        return None;
    }
    p.waits_from.map(|from| from.saturating_add(silence_wait_epochs(state)))
}
