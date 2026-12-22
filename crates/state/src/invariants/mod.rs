//! Whole-state audit: the paper's invariants (the paper's §Verification) as a
//! check that runs after every transition.
//!
//! Run on the COMMIT path (`Replica::commit_block_unchecked`), not only in
//! tests. An audit with no caller on that path lets a break in the transition
//! function be committed, rooted and certified in silence.
//!
//! **What it does not count**: the levy's tallies (`Member.levied`) against
//! what can still come back (the reserve, `State::recovered`, and the legs
//! owed back to the levy), because no exact equation holds between them — a
//! re-denomination floors each tally and each leg on its own while the two
//! are divided to match the book, a leg owed back at dust is forgiven where a
//! receipt closes it, and an exit forfeits a tally while the legs stay.

mod aggregates;
mod capacity;
mod corridors;
mod rows;

use crate::state::State;
use crate::types::{ContractStatus, MemberId, MemberStatus, Owed};

use aggregates::{delta, live, Aggregates};
use capacity::capacity_invariants;
pub(crate) use corridors::corridors_hold_for;
use corridors::{corridor_member_row, corridors_hold};
use rows::{
    amounts_row, balance_row, carried_row, count_row, exit_row, guarantee_row, legs_row, sold_row, stood_row,
    tallies_row, wait_row,
};

#[derive(Debug)]
pub struct Violation(pub String);

/// What the last audit verified, kept so the next one reads only what a block
/// wrote.
///
/// **This never changes a verdict.** It decides only how much of the state is
/// read, which is what makes it safe to be history-dependent: determinism is a
/// claim about the DECISION and not about the work, so a node resuming from a
/// snapshot starts cold, does more of it, and halts on exactly the states a
/// warm node halts on. `audit` itself stays the definition and takes no cache;
/// `audit_with_cache` must agree with it on every state, which is a probe
/// rather than an argument: the driver holds the two to one verdict after
/// every transition in the tree, and
/// `tests/model.rs::a_corrupted_row_is_caught_by_the_delta_as_by_the_definition`
/// corrupts one row at a time behind a warm cache.
///
/// **One family of facts is the exception, and it is named here so that
/// nobody takes it for the rule**: a height a corridor follows never moves
/// back (`heights_hold`). It compares a row with the row the last clean audit
/// saw, which the definition, reading one state, does not have; so only the
/// delta path asks it, and a node starting cold, which has nothing to compare
/// with, does not. It can refuse a state the definition passes and never pass
/// one the definition refuses, and over every state a legal transition
/// reaches the two agree
/// (`tests/corridor.rs::a_repointing_may_re_anchor_a_corridor_below_the_heights_it_held`).
///
/// **An invariant is a conjunction of atoms, and an atom can only change where
/// a row it names was written.** The journals say which rows a block wrote —
/// the audit drains its own channel, never the root's — and for the three maps
/// a clause reads two-sidedly (`members`, `contracts`, `key_index`) they also
/// hand back each row as it stood before the block. So an ordinary block
/// re-checks exactly the atoms that name a written row, before or after, and
/// every other atom is the one the previous clean audit verified and nothing
/// has touched since. What a clause SUMS over the whole ledger — the per-debtor
/// book, the reservations the holds account for — is kept here as an aggregate
/// and moved by each written row's before and after.
///
/// **Invariant 1 is carried by the witness, never by a cut.** Every live hold
/// is a flow (checked per written obligation), each arc's holds sum to its
/// reservation and each reservation fits its stake (2 and 4, per written arc),
/// and each seed's holds sum to its committed flow, which less what is lifted
/// from its arc (`State::lifted`) fits the declaration (2 and 5, whole — they
/// are sized by the seed member count). So the sum of the holds, less the
/// lifted flow each piece's routes give up, is a feasible flow in the pristine
/// network, and for every set the seed it draws from outside, net of what is
/// lifted, is at most its cut.
///
/// The whole audit runs instead whenever the delta cannot be read that way: a
/// cold cache, a drain this cache did not make (the tokens), a journal that
/// recorded `All` (every epoch boundary, a re-denomination, a snapshot), a
/// member row removed (edges and seats name members from the other side, and
/// nothing indexes them that way), or a previous audit that did not find every
/// hold a flow.
#[derive(Default, Clone)]
pub struct AuditCache {
    warm: bool,
    /// Whether the last audit found every live hold a flow.
    witness: bool,
    /// The token each audited journal held after this cache last drained it.
    tokens: [u64; 8],
    agg: Aggregates,
    /// Full cuts actually computed, cumulative. The point of the cache is a
    /// cost, and a cost claim needs a measurement that a probe can read.
    queries: u64,
    /// Whole-state audits this cache has run, cumulative.
    full_audits: u64,
    /// Rows the delta path has examined, cumulative.
    rows: u64,
}

impl AuditCache {
    /// Full max-flow queries this cache has computed since it was created.
    pub fn queries(&self) -> u64 {
        self.queries
    }

    /// Whole-state audits this cache has run since it was created.
    pub fn full_audits(&self) -> u64 {
        self.full_audits
    }

    /// Rows the delta path has examined since this cache was created.
    pub fn rows_examined(&self) -> u64 {
        self.rows
    }
}

/// Check the auditable invariants of the state.
///
/// The cold form, and the definition: it consults nothing and computes every
/// cut. `audit_with_cache` is the same audit reading only what changed.
pub fn audit(state: &State) -> Result<(), Violation> {
    audit_inner(state, None)?;
    cover_certified_whole(state)
}

/// **The cover index's certificate, whole, on the index as the next sync
/// would leave it** (`State::cover_settled`): what `audit_with_cache` checks
/// once it has brought the index in step, so the two audits read one index.
/// An absent index, and one the sync would drop, pass: nothing reads them.
fn cover_certified_whole(state: &State) -> Result<(), Violation> {
    let seeds = state.seed_available();
    match state.cover_settled(&seeds) {
        Some(index) => certify(state, &seeds, &index, None),
        None => Ok(()),
    }
}

/// **The levels' certificate** (`flow::index::CoverIndex::certify_whole`):
/// each level one more than the least of its residual in-neighbours', which
/// at every account is exactness. On the delta path, only where the block
/// could have broken it (`certify_at`: the endpoints of every stake key it
/// wrote, every account whose level moved and their residual out-neighbours,
/// every seed arc whose room moved), given the last audit certified the
/// index; whole after a rebuild, which the induction cannot start from, and on
/// the whole path. A wrong level is a violation like any other: the index is
/// a cost, and a replica whose index is wrong would reserve other arcs than
/// the others do, so it stops here, before it can.
fn certify(
    state: &State,
    seeds: &[(usize, u64)],
    index: &edet_kernel::flow::CoverIndex,
    delta: Option<(&std::collections::BTreeSet<(usize, usize)>, &edet_kernel::flow::index::Moved)>,
) -> Result<(), Violation> {
    let n = state.flow_n();
    let Some(maps) = edet_kernel::flow::index::Maps::new(
        state.edges.graph(),
        &state.reserved,
        &state.committed,
        &state.pool_reserved,
        seeds,
    ) else {
        return Err(Violation("a cover index is kept beside stakes with no debtor-side index".into()));
    };
    match delta {
        Some((arcs, moved)) => index.certify_at(&maps, n, arcs, moved),
        None => index.certify_whole(&maps, n),
    }
    .map_err(|fault| Violation(fault.to_string()))
}

/// The audit a validator runs: the rows a block wrote, when the record of
/// them can be trusted, and the whole state otherwise.
///
/// Identical in verdict to [`audit`] on every state; see [`AuditCache`].
/// Takes `&mut` because it drains the audit's own journal channel.
pub fn audit_with_cache(state: &mut State, cache: &mut AuditCache) -> Result<(), Violation> {
    // The ledger's indexes in step first: a state read off a snapshot holds
    // them stale, and the pool's routes then rebuilt a backers map per debtor.
    state.index_in_step();
    // The cover index in step with the block first (or dropped), so its
    // certificate reads the index the next search would.
    let seeds = state.seed_available();
    let _ = state.cover_in_step(&seeds);
    let drained = delta::Drained::take(state);
    let trusted = cache.warm && cache.witness && drained.tokens == cache.tokens;
    let (verdict, arcs) = match drained.rows() {
        Some(rows) if trusted => match delta::audit(state, &rows, cache) {
            delta::Outcome::Checked(v) => (v, Some(rows.cover_arcs())),
            delta::Outcome::Whole => (full(state, cache), None),
        },
        _ => (full(state, cache), None),
    };
    let verdict = verdict.and_then(|()| {
        let (moved, rebuilt) = state.cover.take_since();
        match state.cover.index() {
            Some(index) => certify(state, &seeds, index, arcs.as_ref().filter(|_| !rebuilt).map(|a| (a, &moved))),
            None => Ok(()),
        }
    });
    match &verdict {
        Ok(()) => {
            cache.warm = true;
            cache.tokens = drained.next_tokens;
        }
        Err(_) => cache.warm = false,
    }
    verdict
}

fn full(state: &State, cache: &mut AuditCache) -> Result<(), Violation> {
    cache.full_audits += 1;
    audit_inner(state, Some(&mut *cache))?;
    cache.agg = Aggregates::build(state).ok_or_else(|| Violation("an aggregate the audit sums overflowed".into()))?;
    Ok(())
}

fn audit_inner(state: &State, mut cache: Option<&mut AuditCache>) -> Result<(), Violation> {
    // FIRST, before any clause below builds a flow sized by it.
    id_space_holds(state).map_err(Violation)?;
    // **The chain's term is at least its floor** (`k::MIN_TERM_EPOCHS`).
    // Genesis data no `ParamKey` reaches, chosen by the ceremony inside the
    // floor (`genesis init --term`), so this compares a stored fact with a
    // constant and never with a dial. A genesis written by hand below it is
    // refused where the store is opened, its first audit: at a term of nothing
    // the balance bound below (`balance_row`) admits one part, and the first
    // credit that merges a part past its stamp halts every validator then.
    if state.params.min_maturity_epochs < edet_kernel::constants::MIN_TERM_EPOCHS {
        return Err(Violation(format!(
            "the chain's term of {} epochs is under the floor of {}",
            state.params.min_maturity_epochs,
            edet_kernel::constants::MIN_TERM_EPOCHS
        )));
    }
    pauses_hold(state).map_err(Violation)?;
    proposals_hold(state).map_err(Violation)?;
    corridors_hold(state).map_err(Violation)?;
    // Conservation: cached per-member debt equals the contract book, and the
    // debtor-side and creditor-side sums agree.
    // **Summed in `u128`, because the sum of a set of amounts is not an
    // amount.** Every row is bounded by `MAX_AMOUNT_MINOR` at the ingress that
    // wrote it, and nothing bounds how MANY of them a book carries — 16,384
    // ceiling-sized claims across two debtors is a legal book that overflows a
    // `u64` total. In a build with overflow checks that add is a panic inside
    // `commit_block_unchecked`, on every honest node, at the same height; in
    // one without, both sides of the comparison below wrap together and the
    // audit reports agreement it did not check. Widened, an overflow anywhere
    // under this can only ever be a `Violation` — the fail-stop the engine
    // already ends its loop on, with the reason named.
    let mut by_debtor: std::collections::BTreeMap<u64, u128> = Default::default();
    let mut in_default: std::collections::BTreeMap<u64, u128> = Default::default();
    let mut total_outstanding: u128 = 0;
    // Who has bought, on the book's record: a window stands only before its
    // row's first purchase (`stood_row`).
    let mut buyers: std::collections::BTreeSet<MemberId> = Default::default();
    for c in state.contracts.values() {
        if c.owed == Owed::Purchase {
            buyers.insert(c.debtor);
        }
        // `accept` refuses a self-dealing contract, so one existing means some
        // MINTING path built what the entry path forbids: a member who owes
        // themselves can discharge by their own signature alone, which is the
        // one authority the alphabet never grants. A leg, owed to the
        // community or, once the levy has lent it, back to the levy, is the
        // row that names its own debtor where a creditor would stand, because
        // it is owed to nobody in particular.
        if c.debtor == c.creditor && !matches!(c.owed, Owed::Community | Owed::Levy) {
            return Err(Violation(format!("contract {} has member {} on both sides", c.id, c.debtor)));
        }
        // A guaranteed row names the member that invited its debtor and stood
        // behind its first purchase (`sale::guarantee`): a purchase, never the
        // debtor's own, naming a row that is there, since the sweep retires no
        // row a guarantee names (`apply::retire_empty_rows`).
        guarantee_row(state, c)?;
        carried_row(state, c)?;
        amounts_row(c)?;
        match c.status {
            ContractStatus::Active | ContractStatus::Expired => {
                *by_debtor.entry(c.debtor).or_insert(0) += c.outstanding as u128;
                total_outstanding += c.outstanding as u128;
                if c.status == ContractStatus::Expired {
                    *in_default.entry(c.debtor).or_insert(0) += c.outstanding as u128;
                }
            }
            _ => {
                if c.outstanding != 0 {
                    return Err(Violation(format!("closed contract {} carries outstanding {}", c.id, c.outstanding)));
                }
            }
        }
    }
    // Amounts are minor units, so this is EXACT equality and not a tolerance.
    // A tolerance here is a claim that the two sides may legitimately differ
    // by a little, and they may not: `debt_out` is a cache of the book and the
    // book is the definition. With `f64` on both sides and a `1e-6` slack, the
    // audit's verdict would be a function of how many payments an account had
    // taken — a busy account accumulates representation error until it crosses
    // the tolerance and every honest node halts on a ledger nothing is wrong
    // with (2,000 claims of a million and 200,000 partial discharges drift
    // 4e-5 from the recount, forty times the slack). Integers have no such
    // drift and need no such slack.
    let mut total_cached: u128 = 0;
    for (id, m) in &state.members {
        corridor_member_row(state, *id, m).map_err(Violation)?;
        tallies_row(state, *id, m).map_err(Violation)?;
        count_row(state, *id, m).map_err(Violation)?;
        exit_row(state, *id, m).map_err(Violation)?;
        wait_row(state, *id, m).map_err(Violation)?;
        let book = by_debtor.get(id).copied().unwrap_or(0);
        if m.debt_out as u128 != book {
            return Err(Violation(format!("member {id}: cached debt {} vs book {}", m.debt_out, book)));
        }
        // What the member has in default is the other cache of the book: its
        // expired rows, exactly. `Exit` and the write floor read it.
        let defaulted = in_default.get(id).copied().unwrap_or(0);
        if m.rep.open_default as u128 != defaulted {
            return Err(Violation(format!(
                "member {id}: open default {} vs {} the book has expired",
                m.rep.open_default, defaulted
            )));
        }
        total_cached += m.debt_out as u128;
    }
    // A debtor with expired rows and no member row is counted by the book
    // clause above, which every expired row is part of.
    if total_cached != total_outstanding {
        return Err(Violation(format!("conservation: cached {total_cached} vs book {total_outstanding}")));
    }
    // **Balances: the other face of what is owed to the community.** Every
    // unit of positive balance was written by a purchase together with a unit
    // of covered debt, and every receipt or run-down retires one of each, as
    // the levy does by moving a leg it lends from the community to the holders
    // it took from (a row `Owed::Levy` owes the community nothing), so the two
    // sums are EQUAL — the medium's conservation law, and what makes
    // "only a balance pays a debt" arithmetic rather than a rule. The reserve
    // (`State::recovered`) is negative debt too, held by nobody: what seed
    // members paid back for the holders a levy took from, and what would have
    // reached an exited row. Per member, the
    // dated parts are the balance, and a member holding a balance owes nothing:
    // a receipt pays down before it holds.
    let mut positive: u128 = state.recovered as u128;
    for (id, m) in &state.members {
        balance_row(state, *id, m).map_err(Violation)?;
        legs_row(state, *id, m).map_err(Violation)?;
        sold_row(state, *id, m).map_err(Violation)?;
        stood_row(state, *id, m, buyers.contains(id)).map_err(Violation)?;
        positive += m.pos as u128;
    }
    let community: u128 = state
        .contracts
        .values()
        .filter(|c| live(c))
        .map(|c| c.community_part() as u128)
        .sum();
    if positive != community {
        return Err(Violation(format!("balances: {positive} held against {community} owed to the community")));
    }
    // Operation bonds: encumbrance is a reservation, never a balance, so it
    // is deliberately ABSENT from the conservation sum above — a bond that
    // showed up in `total_cached` would be indistinguishable from debt and
    // would mean the ledger had quietly charged for a write. What must hold is that
    // every forfeited amount still belongs to a real member — it is a future
    // obligation of that member, and an entry naming nobody could never be
    // minted against anyone. Non-negativity is not checked here and needs no
    // check: every stored amount is a `u64`, so the type carries the floor
    // that a comparison used to.
    // `bond_free_used` is deliberately NOT audited against the allowance.
    // The counter records what was spent under the allowance in force at the
    // time, and the allowance can legitimately fall below it — a governance
    // amendment mid-epoch, or a charter change — without anything being
    // wrong. It is compared at the gate and reset at every boundary; there is
    // no invariant relating the two in stored state. A write to `Params`
    // marks no row either, so the delta path would not ask it again of the
    // members it did not write.
    //
    // What a forfeit is worth is not asked either: no figure bounds it. It
    // only grows by what a forfeiture took, and a re-denomination floors it
    // and drops an entry floored to nothing, since the entry keeps its row
    // from retiring. A member's bonds are asked of its own row (`tallies_row`).
    for (id, &forfeit) in &state.forfeit_reserve {
        if !state.members.contains_key(id) {
            return Err(Violation(format!("forfeit reserve for unknown member {id}")));
        }
        if forfeit == 0 {
            return Err(Violation(format!("forfeit reserve of nothing kept for member {id}")));
        }
    }

    // Cascade listing edges are symmetric in both directions.
    for (id, m) in &state.members {
        for b in m.beneficiaries.keys() {
            // The self entry is a share, not a support relationship: it has
            // no reverse edge by design.
            if b == id {
                continue;
            }
            let ok = state.members.get(b).map(|bm| bm.supporters_of.contains(id)).unwrap_or(false);
            if !ok {
                return Err(Violation(format!("listing edge {id}->{b} missing reverse")));
            }
        }
        for s in &m.supporters_of {
            let ok = state
                .members
                .get(s)
                .map(|sm| sm.beneficiaries.contains_key(id))
                .unwrap_or(false);
            if !ok {
                return Err(Violation(format!("reverse edge {s}->{id} missing listing")));
            }
        }
    }
    // Every declared seed belongs to a member the ledger knows.
    //
    // There is no second map recording which part of a seed is external, and
    // so nothing to hold against this one: a declaration cannot be raised at
    // all, so every unit of every seed was seated by a ceremony and
    // `seed_members` IS the external record. A fact stored twice is a fact that
    // can drift.
    for id in state.seed_members.keys() {
        if !state.members.contains_key(id) {
            return Err(Violation(format!("seed member {id} is not a member")));
        }
    }
    seed_roll_fits(state).map_err(Violation)?;
    // Validators are active members holding a consensus key the set can
    // resolve. The key half fails CLOSED at `EdetValidatorSet::build`, which
    // is a halt rather than a smaller quorum — so the ledger must never reach
    // a state where a validator has none.
    for (v, &power) in &state.validators {
        validator_power(*v, power).map_err(Violation)?;
        let Some(m) = state.members.get(v) else {
            return Err(Violation(format!("validator {v} not an active member")));
        };
        if !matches!(m.status, crate::types::MemberStatus::Active) {
            return Err(Violation(format!("validator {v} not an active member")));
        }
        if m.consensus_key.is_none() {
            return Err(Violation(format!("validator {v} has no consensus key")));
        }
    }
    // Arbitration attestations only from the pinned panel.
    for c in state.contracts.values() {
        match &c.arb {
            Some(t) => {
                for a in c.arb_attestations.keys() {
                    if !t.arbiters.contains(a) {
                        return Err(Violation(format!("contract {}: non-panel attestation", c.id)));
                    }
                }
            }
            None => {
                if !c.arb_attestations.is_empty() {
                    return Err(Violation(format!("contract {}: attestations without terms", c.id)));
                }
            }
        }
    }
    capacity_invariants(state, cache.as_deref_mut())?;
    // Key index round-trips, in BOTH directions.
    //
    // The forward direction alone (index -> member holds it) was blind to the
    // failure that matters: `rotate_finalize` overwriting an index entry left
    // one key in two members' `keys` while the index named only one of them,
    // and the other member became unresolvable by `member_of_key` for the rest
    // of its life — invisible to `whois`, to viewer auth and to the pending
    // pool, while `require_signed` (which reads `member.keys`, not the index)
    // still accepted its key. One key, one member, checked from both ends.
    // A key a rotation retired is indexed to the account it left, and signs
    // nothing: it names the account for good (`Member.retired_keys`).
    for (key, id) in &state.key_index {
        let ok = state.members.get(id).map(|m| m.holds_key(key)).unwrap_or(false);
        if !ok {
            return Err(Violation(format!("key index stale for member {id}")));
        }
    }
    for (id, m) in &state.members {
        if m.retired_keys.iter().any(|k| m.has_key(k)) {
            return Err(Violation(format!("member {id} signs with a key it retired")));
        }
        if m.status == MemberStatus::Exited {
            continue;
        }
        for key in m.keys.iter().chain(m.retired_keys.iter()) {
            match state.key_index.get(key) {
                Some(owner) if owner == id => {}
                Some(owner) => return Err(Violation(format!("key held by member {id} is indexed to member {owner}"))),
                None => return Err(Violation(format!("member {id} holds a key absent from the index"))),
            }
        }
    }
    // A consensus key is never a member key, in either direction. One key as
    // both is a validator host holding an economic signature, which is the
    // separation the field exists to keep; `set_consensus_key` refuses a
    // member key and `key_is_claimed` refuses a consensus key, and this is
    // what says the two refusals were enough.
    //
    // And no consensus key belongs to two members: `set_consensus_key` and
    // `key_is_claimed` refuse a claimed key, a validator set resolves one
    // member for each key it names, and a pair sharing one is a set that
    // counts one signature as two.
    let mut held: std::collections::BTreeMap<crate::types::Key, MemberId> = Default::default();
    for (id, m) in &state.members {
        if let Some(ck) = m.consensus_key {
            if let Some(owner) = state.key_index.get(&ck) {
                return Err(Violation(format!("validator {id}'s consensus key is member {owner}'s member key")));
            }
            if let Some(other) = held.insert(ck, *id) {
                return Err(Violation(format!("members {other} and {id} hold the same consensus key")));
            }
        }
    }
    let _ = cache;
    Ok(())
}

/// **The id space is one the ledger could have issued, and holds every
/// member**: `next_member` at most `State::MAX_MEMBER_IDS`, and past every
/// member's id. Asked before any other clause, because the flows the audit
/// builds are sized by `next_member` (`State::flow_n`), and nothing else
/// compares it with the members a state holds: retiring a row leaves no trace
/// of its id, so an id space far above the members is lawful, and one past
/// the ceiling would otherwise be audited by an allocation of that size.
pub fn id_space_holds(state: &State) -> Result<(), String> {
    if state.next_member > State::MAX_MEMBER_IDS {
        return Err(format!(
            "the ledger names an id space of {} members, past the {} a ledger may issue",
            state.next_member,
            State::MAX_MEMBER_IDS
        ));
    }
    if let Some((&last, _)) = state.members.last_key_value() {
        if last >= state.next_member {
            return Err(format!("member {last} holds an id the ledger has not issued (next is {})", state.next_member));
        }
    }
    Ok(())
}

/// **The pauses are a record of outages** (`State::pauses`): each entry adds
/// at least one day to the total before it, and none is keyed past the epoch
/// the ledger stands at, since the block that resumes after an outage writes
/// its entry at the epoch it then advances to. A map of a handful of entries,
/// read on both paths. Nothing here compares an epoch with the clock: time is
/// the node's to keep monotonic, not the state machine's.
fn pauses_hold(state: &State) -> Result<(), String> {
    let mut total = 0u64;
    for (&from, &days) in &state.pauses {
        if days <= total {
            return Err(format!("the pause from epoch {from} totals {days} days, not more than the {total} before it"));
        }
        if from > state.epoch {
            return Err(format!("a pause from epoch {from}, past the epoch {} the ledger stands at", state.epoch));
        }
        total = days;
    }
    Ok(())
}

/// A validator's voting power is within the ceiling consensus sums under
/// (`k::MAX_VALIDATOR_POWER`), a constant: `EdetValidatorSet::build` fails
/// closed on one past it, so the ledger must never reach a set it cannot build.
fn validator_power(id: MemberId, power: u64) -> Result<(), String> {
    let ceiling = edet_kernel::constants::MAX_VALIDATOR_POWER;
    if power > ceiling {
        return Err(format!(
            "validator {id} holds a voting power of {power}, past the {ceiling} one validator may hold"
        ));
    }
    Ok(())
}

/// **The seed roll sums in a `u64`.** `State::external_minor` adds every
/// declaration in one, wherever the seed weighs a vote, and a re-denomination
/// is refused where it would carry the roll past one (`State::seeds_survive`).
/// A declaration is not held to a ceiling of its own: `seed::admissible` bounds
/// what an amendment adds by the rate of an epoch, a number that moves with the
/// roll, and `k::MAX_AMOUNT_MINOR` bounds what an ingress names, which a
/// re-denomination upward legally exceeds.
fn seed_roll_fits(state: &State) -> Result<(), String> {
    let roll: u128 = state.seed_members.values().map(|&s| s as u128).sum();
    if roll > u64::MAX as u128 {
        return Err(format!("the seed members' declarations sum to {roll}, past what a u64 holds"));
    }
    Ok(())
}

/// **A wait starts no earlier than the epoch its proposal opened and no later
/// than the epoch the ledger stands at** (`Proposal.waits_from`): the assent
/// or the boundary that starts it writes the epoch it stands at, and nothing
/// moves it after. On an enacted proposal it is history, the record that the
/// act waited, held to the same bounds. **And every member who assented is on
/// the ledger.** The proposals are a handful of rows, read whole on both
/// paths.
fn proposals_hold(state: &State) -> Result<(), String> {
    for p in state.proposals.values() {
        // An assent is a member's, and the row stays: the sweep retires none a
        // proposal names (`apply::retire_empty_rows`). It is not asked to be a
        // seed member's TODAY, since a seed member that withdrew its seed
        // keeps the assent it gave, which counts for nothing from then on.
        if let Some(a) = p.assents.iter().find(|a| !state.members.contains_key(a)) {
            return Err(format!("proposal {} records the assent of member {a}, who is not on the ledger", p.id));
        }
        let Some(from) = p.waits_from else { continue };
        if from < p.opened_epoch || from > state.epoch {
            return Err(format!(
                "proposal {} waits from epoch {from}, outside the epochs {} it opened to {} the ledger stands at",
                p.id, p.opened_epoch, state.epoch
            ));
        }
    }
    Ok(())
}
