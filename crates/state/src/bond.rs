//! Operation bonds: the transition-class schedule and the admission gate.
//!
//! A bond is *reserved*, never collected. It encumbers the submitter's own
//! headroom for `bond_release_epochs` and then returns, so no balance moves
//! and conservation is untouched — the ledger stays feeless in the strict
//! sense that no party is ever credited for another member's traffic.
//!
//! The one asymmetry that carries the whole design: `bond_of` returns zero
//! for every *state-shrinking* class. A member at its ceiling, or one whose
//! capacity has collapsed to the staked base under an open default, must
//! always be able to repay (a `Sale` whose whole amount nets) and exit — a bond that could strand a
//! member inside their own default would turn a recoverable failure into an
//! absorbing one, which is a strictly worse system than the unbonded one this
//! replaces.

use std::collections::{BTreeMap, BTreeSet};

use edet_kernel::flow;

use crate::tx::Tx;
use crate::types::{Key, MemberId};

/// Bond multiple for a transition class, in units of `params.bond_unit`.
///
/// Zero means free forever, not "free for now": these classes either shrink
/// state, unblock a stuck member, or are already bounded by state the
/// attacker would have to pay for first.
///
/// **Every zero here has to survive the question "how many of these can one
/// member force in an epoch?"** — because a zero-priced transition is unlimited
/// and each accepted transaction burns a replay id, so T4's bound (allowance
/// plus headroom over the bond) does not apply to it at all. A repaying `Sale`
/// is bounded by an outstanding amount on a row that was bonded at creation,
/// and by the installment floor;
/// `Exit` closes what it touches; the cranks are idempotent;
/// `Assent` and `ArbAttest` are one per pair. `DeclareSeed` is the one that
/// would answer "unlimited" — see below.
///
/// It takes the state because one class's answer genuinely depends on it, and
/// the alternative was two schedules that could disagree. This is the only
/// schedule; `views` serves the public quote from it and `due` gates on it.
pub fn bond_multiple(state: &crate::state::State, tx: &Tx) -> f64 {
    match tx {
        // --- state-shrinking, or the recovery path: always free -----------
        // Discharge, plus the transitions that let a member wind down and
        // leave. Charging these is what would make a default absorbing (see
        // the module note). A repayment is a sale whose whole amount nets
        // against IOUs (`sale::repays`), and it is the one discharge a debtor
        // and creditor with no allowance between them can still make.
        // A payment that only pays debts down is free for the same reason: a
        // buyer spending its balance to pay what the seller owes shrinks both
        // and books nothing (`sale::pays_down`).
        Tx::Sale { seller, buyer, amount, arb: None, .. }
            if crate::sale::repays(state, seller, buyer, *amount).is_some()
                || crate::sale::pays_down(state, seller, buyer, *amount).is_some() =>
        {
            0.0
        }
        Tx::Exit { .. } => 0.0,
        // **Lowering** a seed is the seed member accepting less liability,
        // and it is already floored at the committed flow: a member must never
        // be priced out of reducing what they stand behind. That argument is
        // about one DIRECTION, and applying it to both makes a raise free and
        // unlimited: one member can force **5,000** `DeclareSeed`
        // transitions in a single epoch, burning 5,000 replay ids, with its
        // bond encumbrance still at zero and its headroom untouched. Nothing
        // else on this free list answers "unlimited" — a raise is not
        // idempotent, does not shrink state, and is not the recovery path — so
        // the direction decides.
        //
        // **And the direction is not enough: the STEP decides too.** A
        // lowering of one minor unit is as free as a lowering of half, and
        // `seed / 0.01` of them are free durable writes, each moving the roll
        // the write gate's memo is keyed on. Free is a lowering by at least a
        // `MAX_INSTALLMENTS`th of the declaration or onto the committed floor,
        // where there is no larger one to make — the installment floor's
        // shape (`apply::below_installment_floor`); a smaller step is bonded.
        Tx::DeclareSeed { member, seed } => {
            let (current, want) = seed_lowering(state, *member, *seed);
            if lowers_by_a_step(current, want) || (want < current && want == state.seed_floor(*member)) {
                0.0
            } else {
                1.0
            }
        }
        // The permissionless default crank. Idempotent — it succeeds at most
        // once per contract — so successful cranks are bounded by the
        // contract book, which was itself bonded at creation. Charging it
        // would also be unenforceable: it carries no signer to bill.
        Tx::MarkExpired { .. } => 0.0,
        // Bounded by state someone already paid for: assent is idempotent per
        // (member, proposal) and proposals cost; arbiter attestations come
        // only from a pinned panel inside a closing window. Neither is an
        // unbounded channel, and billing a member for governing or for
        // discharging an arbiter's duty would price participation itself.
        // `Withdraw` destroys the proposal it names, so it can be called once
        // per proposal that was paid for.
        Tx::Assent { .. } | Tx::ArbAttest { .. } | Tx::Withdraw { .. } => 0.0,
        // Defensive halves of key rotation: the veto is a guardian stopping a
        // theft, and finalize merely completes a request whose bond was
        // already paid at `RotateRequest`.
        Tx::RotateVeto { .. } | Tx::RotateFinalize { .. } => 0.0,
        // The forfeiture crank itself, for the same reason `MarkExpired` is
        // free: pricing the transition that sanctions an abuser would let the
        // abuser's own traffic raise the cost of stopping it.
        Tx::ForfeitBonds { .. } => 0.0,

        // --- permanent state growth: the expensive classes -----------------
        // A proposal is permanent and globally visible. Already gated by the
        // establishment floor — an author the community has put nothing
        // behind cannot propose at all — so this is the second lock on a door
        // that is not open to a fresh account in the first place.
        Tx::Propose { .. } => 2.0,

        // --- ordinary state-growing transitions ----------------------------
        Tx::Sale { .. } => 1.0,
        Tx::Extend { .. } => 1.0,
        Tx::RegisterGuardians { .. } | Tx::RotateRequest { .. } => 1.0,
        // A durable row on the member, and an unlimited free channel if it
        // were not priced — a key can be re-registered as often as anyone
        // likes, and each one burns a replay id.
        Tx::SetConsensusKey { .. } => 1.0,
        Tx::ListBeneficiaries { .. } => 1.0,
        // A call-off of a pending exit: the request it undoes is free, so the
        // pair is a write a member could repeat without end if this were free
        // too (`apply::stay`).
        Tx::Stay { .. } => 1.0,

        // --- corridors ----------------------------------------------------
        // A send is a purchase and a durable record, bonded on its sender like
        // a `Sale`'s buyer. A mirror is priced as a `Sale` is: it writes a row
        // or an obligation here at the price the partner's member set, so the
        // corridor row's budget pays it first and the seller, the only signer,
        // where the row cannot (`due_after`). The other four are free, each
        // for the reason that makes its precondition its own destruction: a
        // refusal advances the partner's watermark and takes its number once,
        // in order, on evidence that a partner's send (itself bonded there)
        // exists; a settlement closes the one send it names; a set update
        // must change the recorded set and read a partner height past the
        // recorded one, so the next needs a newer view of a set that moved;
        // a unit update must change the recorded unit and read a partner
        // height past the one it was read at, so the next needs a newer
        // re-denomination of the partner's.
        Tx::CorridorSend { .. } => 1.0,
        Tx::CorridorMirror { .. } => 1.0,
        // A forward writes a purchase and a send's record here on a
        // partner's say-so and nobody's signature: priced as a mirror is, to
        // the inbound corridor row's budget alone (`due_after`), so what a
        // partner can make this ledger write is what this ledger's own
        // members put behind the row.
        Tx::CorridorForward { .. } => 1.0,
        Tx::CorridorRefuse { .. }
        | Tx::CorridorSettle { .. }
        | Tx::CorridorSetUpdate { .. }
        | Tx::CorridorPartnerUnit { .. } => 0.0,
    }
}

/// A seed declaration beside the one a `DeclareSeed` asks for, on the minor
/// grid: the member's current and the wanted.
fn seed_lowering(state: &crate::state::State, member: crate::types::MemberId, seed: f64) -> (u64, u64) {
    (state.seed_members.get(&member).copied().unwrap_or(0), crate::state::State::to_minor(seed))
}

/// Whether `want` is a lowering of `current` by at least a
/// `MAX_INSTALLMENTS`th of it.
fn lowers_by_a_step(current: u64, want: u64) -> bool {
    want < current && ((current - want) as u128) * (edet_kernel::constants::MAX_INSTALLMENTS as u128) >= current as u128
}

/// **The multiple quoted to a caller who is no party to `tx`.** The schedule's,
/// except for the two classes whose price reads a party's book. Whether a
/// `Sale` is a free repayment or payment down turns on the seller's rows and
/// the buyer's negative debt (`sale::repays`, `sale::pays_down`), both sealed
/// where amounts are, so a stranger bisecting the amount would read them back:
/// a stranger is quoted what a purchase pays; the parties, the class their
/// draft is. And whether a `DeclareSeed` lowering is free turns, beside the
/// step, on the flow committed through the seed member (`State::seed_floor`),
/// sealed to everybody but the member, whose exact figure a scan of the wanted
/// declaration across the last step would read at the one point priced free:
/// a stranger is quoted the step alone, and the lowering the floor could still
/// waive is a ceiling (`public_is_ceiling`).
pub fn public_multiple(state: &crate::state::State, tx: &Tx) -> f64 {
    match tx {
        Tx::Sale { .. } => 1.0,
        Tx::DeclareSeed { member, seed } => {
            let (current, want) = seed_lowering(state, *member, *seed);
            if lowers_by_a_step(current, want) {
                0.0
            } else {
                1.0
            }
        }
        _ => bond_multiple(state, tx),
    }
}

/// **Whether `public_multiple` is only a ceiling**: the ledger may still find
/// the transition cheaper when it commits, on a book the quote did not read.
/// A sale that is no arbitrated one may turn out a free repayment or payment
/// down; a seed lowering short of a step may land on the committed floor.
pub fn public_is_ceiling(state: &crate::state::State, tx: &Tx) -> bool {
    match tx {
        Tx::Sale { arb: None, .. } => true,
        Tx::DeclareSeed { member, seed } => {
            let (current, want) = seed_lowering(state, *member, *seed);
            want < current && !lowers_by_a_step(current, want)
        }
        _ => false,
    }
}

/// **Does this transition carry a signature at all?**
///
/// `MarkExpired`, `ForfeitBonds` and `RotateFinalize` are the three
/// permissionless cranks: nobody has to be authorised to submit one,
/// `bond::due` answers `Free` from the schedule before it ever asks who would
/// pay, and the first two run at every epoch boundary (`apply::sweep_cranks`)
/// before any block's transactions do, so a submitted one finds the work done
/// and is refused (bar a `ForfeitBonds` for a bond placed after the sweep
/// skipped a member holding no more than dust); the variants stay because the alphabet is appended to.
///
/// Which is why a crank that finds nothing to do must not spend a replay id.
/// There is no consent to defer (that is what the deferred-replay policy in
/// `apply` protects, and a signature is what it protects), and all three are
/// pure state checks that mutate nothing on refusal. Without this, a key
/// belonging to nobody wrote 200 of 200 ids into state the root hashes by
/// cranking contracts that do not exist — and `RotateFinalize`, admitted
/// signerless at the ingress but missing from this list, recorded fifty of
/// fifty refusals into a replay bucket the root re-encodes whole on every
/// block, at 110 ms per million ids.
///
/// **This is the ONE list.** The node's ingress asks it to decide whether an
/// empty signer set is admissible (`block::is_permissionless` delegates here),
/// so the transitions that may arrive unsigned and the transitions whose
/// refusal leaves nothing behind cannot drift apart.
pub fn is_permissionless(tx: &Tx) -> bool {
    matches!(
        tx,
        Tx::MarkExpired { .. }
            | Tx::ForfeitBonds { .. }
            | Tx::RotateFinalize { .. }
            | Tx::CorridorRefuse { .. }
            | Tx::CorridorSettle { .. }
            | Tx::CorridorSetUpdate { .. }
            | Tx::CorridorPartnerUnit { .. }
            | Tx::CorridorForward { .. }
    )
}

/// The signers that resolve to a member with a row, in ASCENDING MEMBER ID —
/// the order every billing decision is taken in.
///
/// **Order-independence is the security property.** "Whoever signed first"
/// bills by envelope order, which is chosen by whoever assembles the
/// transaction rather than by the parties: the digest every co-signer verifies
/// covers `(tx, nonce, not_after_epoch)` and deliberately NOT `signers`, so
/// that collecting signatures in a different order does not change the
/// transaction's id — and a co-signer therefore cannot see, in what they
/// signed, that they have been placed first. A counterparty assembles every
/// envelope victim-first, bills the victim for the whole exchange, and three
/// epochs of denials arm the permissionless `ForfeitBonds` crank. That every
/// signature is verified is no answer: it conflates consent to the TRANSACTION
/// with consent to bearing its bond. Canonical order is a function of WHO
/// signed rather than of how the envelope was laid out, so it cannot be steered
/// by whoever assembles it.
///
/// An empty list is a REFUSAL for any priced class (`Due::Unpayable`), never
/// "free". A trade may name a party by key, so a ring of free keys signing an
/// `Sale` between two of themselves resolves to no member at all — and "no
/// payer means free" would hand them an unbounded creation channel on the one
/// transition that creates accounts, with nobody having earned anything to
/// reach it.
///
/// The permissionless cranks are unaffected: they are priced at zero, and `due`
/// answers `Free` from the schedule before it ever asks who would pay.
pub(crate) fn payers(state: &crate::state::State, signers: &[Key]) -> Vec<MemberId> {
    signers
        .iter()
        .filter_map(|k| state.member_signing(k))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// The member billed for a transition against current state, or `None` when
/// nobody present can be billed at all.
///
/// **The FIRST signer in canonical order who can pay**, allowance before bond,
/// rather than whoever holds the most headroom. What that keeps is the
/// property the rule exists for: a co-signer with headroom still pays when the
/// first has none, so a newcomer's first trade is still billed to the
/// established member who chose to make it — the same member already taking
/// the first uncovered risk, and the reason the free allowance does not carry a
/// fresh account (see `due`). What it changes is who pays when both can.
///
/// **And it is what makes the cut memoisable.** Ranking two signers by headroom
/// needs both headrooms EXACTLY; asking whether one signer can pay is a
/// threshold test, which a lower bound answers whenever it passes. `seed_reach`
/// is a pristine cut and falls only at decay, on `DeclareSeed` and on a
/// rescale, so a stored value is a valid lower bound until one of those — which
/// is what `GateCache` keeps and `due_with_cache` spends.
pub fn bonded_party(state: &crate::state::State, tx: &Tx, signers: &[Key]) -> Option<MemberId> {
    match due(state, tx, signers) {
        Due::Free => None,
        Due::Unpayable => None,
        Due::Allowance(id) | Due::Slot(id) | Due::Bond(id, _) | Due::Seat { payer: id, .. } => Some(id),
        Due::Drawn { sponsor, .. } => Some(sponsor),
    }
}

/// **A memo of `seed_reach`, held as a LOWER BOUND.**
///
/// Both questions the write gate asks — is this member established, and does
/// their headroom cover this bond — read `seed_reach_minor`, which is a full
/// pristine max-flow cut over the whole stake graph. An ordinary bonded
/// transaction asked for one or two of them on every write.
///
/// `seed_reach` is a maximum flow, and a maximum flow is MONOTONE in every
/// capacity: it can only fall when an edge, a seed or the id space falls.
/// Exactly three things lower one — `flow::decay` at an epoch boundary,
/// `DeclareSeed` (which may only ever lower a declaration), and `rescale` —
/// so a value stored under `(epoch, params, seed_members)` stays a valid lower
/// bound until one of those three moves. `stake` only raises, and exit,
/// suspension and retirement touch status and rows rather than the graph.
///
/// A lower bound answers a THRESHOLD test whenever it passes, which is why the
/// billing rule is "the first signer who can pay" and not "the signer with the
/// most": two lower bounds cannot rank two signers, but either one settles
/// "does this cover the bond". A bound that FAILS is recomputed exactly before
/// any verdict is taken, so the cached form's answer equals `due`'s on every
/// state — never "refused on a stale bound", which would be a censorship
/// channel keyed on how long ago somebody last traded.
///
/// A restart starts cold, like the audit cache: cold is correct and simply
/// costs the first read.
#[derive(Clone, Debug, Default)]
pub struct GateCache {
    /// The state this memo is about. `None` until the first use.
    key: Option<GateKey>,
    reach: std::collections::BTreeMap<MemberId, u64>,
    /// How many cuts this cache has actually computed — what the cost probes
    /// read, and what a probe asserts does not move over an epoch of ordinary
    /// traffic.
    queries: u64,
}

/// Everything a stored `seed_reach` is only valid under.
#[derive(Clone, Debug, PartialEq)]
struct GateKey {
    epoch: u64,
    params: crate::params::Params,
    seed_members: std::collections::BTreeMap<MemberId, u64>,
}

impl GateCache {
    /// Cuts computed since this cache was created — including the ones a
    /// failed bound forced. Read by the cost probes and by
    /// `an_ordinary_bonded_transaction_computes_no_cut`.
    pub fn queries(&self) -> u64 {
        self.queries
    }

    /// Drop everything if the state this memo was about has moved.
    ///
    /// Keyed on the three things that can LOWER a cut, and on nothing else: a
    /// key that included, say, the member count would throw the memo away on
    /// every seat, which is the shape that makes a memo pay for nothing.
    ///
    /// **Compared in place, cloned only on a miss**: every gate call asks, and
    /// a key built to be compared cloned the parameters and the whole seed roll
    /// each time to throw them away on a hit, which is every call of an epoch
    /// but its first.
    fn rekey(&mut self, state: &crate::state::State) {
        let fresh = self.key.as_ref().is_some_and(|k| {
            k.epoch == state.epoch && k.params == state.params && k.seed_members == state.seed_members
        });
        if !fresh {
            self.key = Some(GateKey {
                epoch: state.epoch,
                params: state.params.clone(),
                seed_members: state.seed_members.clone(),
            });
            self.reach.clear();
        }
    }

    /// A lower bound on `seed_reach_minor(id)`: what a read this epoch found,
    /// or nothing.
    fn bound(&self, id: MemberId) -> u64 {
        self.reach.get(&id).copied().unwrap_or(0)
    }

    /// Read `id`'s reach up to `limit` (`State::seed_reach_minor_up_to`) and
    /// keep what it found as a bound: the least of the reach and the limit,
    /// which is never more than the reach.
    fn read(&mut self, state: &crate::state::State, id: MemberId, limit: u64) -> u64 {
        let v = state.seed_reach_minor_up_to(id, limit);
        self.queries += 1;
        let held = self.reach.entry(id).or_insert(0);
        *held = (*held).max(v);
        v
    }
}

/// `State::bond_headroom_minor`, over the cached `seed_reach`.
///
/// The negative debt added and the three subtractions are exact state, so a
/// lower bound on the cut is a lower bound on the headroom — which is all a
/// threshold test needs.
fn headroom_cached(state: &crate::state::State, id: MemberId, cache: &mut GateCache) -> u64 {
    let Some(m) = state.members.get(&id) else { return 0 };
    if !matches!(m.status, crate::types::MemberStatus::Active) {
        return 0;
    }
    let net = |reach: u64| {
        reach
            .saturating_add(m.pos)
            .saturating_sub(m.debt_out)
            .saturating_sub(m.bond_enc())
            .saturating_sub(state.forfeit_reserve.get(&id).copied().unwrap_or(0))
    };
    net(cache.bound(id))
}

/// What a transition costs against current state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Due {
    /// Costs nothing and never can: a zero-bond class.
    Free,
    /// Covered by this member's remaining free allowance, which the gate must
    /// spend — the one part of the decision that is a mutation, and therefore
    /// the one part `due` cannot perform itself.
    Allowance(MemberId),
    /// Covered by the one self-act this member's seat paid for
    /// (`Member::seat_slot`), which the gate must spend the same way.
    Slot(MemberId),
    /// Requires this much headroom from this member, in minor units. A
    /// non-seating bonded write.
    Bond(MemberId, u64),
    /// A bonded write that also SEATS `rows` rows, and so needs two things of
    /// `payer` at once: `bond` of work headroom, and `rows` seats of reach.
    ///
    /// The two are different budgets answering different questions. Headroom
    /// is a rate — it refills every epoch, so what it buys over time is
    /// unbounded — and a row is a stock, hashed into every state root and
    /// retired by nothing. So a row is priced by a reservation on the graph
    /// that is never released, and the work bond is charged beside it exactly
    /// as `Bond` charges it.
    Seat { payer: MemberId, bond: u64, rows: u32 },
    /// A trade seating ONE row that no signer can sponsor, whose seat the
    /// ledger holds on `sponsor`, a member who owes `party` — the one member
    /// the trade names (`State::drawn_sponsor`). No work bond: nobody who
    /// signed holds both budgets — a signer whose headroom is a balance has
    /// no reach to seat on — the sponsor signed nothing, and the write is
    /// priced by the seat itself, a stock bounded per (seller, buyer) pair and
    /// returned only when the row retires empty.
    Drawn { sponsor: MemberId, party: MemberId },
    /// A priced class that nobody present can pay for: no signer resolves to a
    /// member. Refused, because the alternative is a free write channel
    /// available to anyone holding a fresh key (see `bonded_party`).
    Unpayable,
}

/// Classify a transition's bond against current state, without mutating
/// anything.
///
/// This is the single source of truth for the decision, shared by the
/// authoritative gate in `apply` and the advisory screens at mempool
/// admission and block proposal. They must not be allowed to drift: an
/// ingress screen stricter than the gate would silently censor valid
/// traffic, and one looser than the gate would defeat the point of screening
/// at all.
pub fn due(state: &crate::state::State, tx: &Tx, signers: &[Key]) -> Due {
    due_with_cache(state, tx, signers, &mut GateCache::default())
}

/// `due`'s answer, computed against a cache of `seed_reach` LOWER BOUNDS.
///
/// **It must agree with `due` on every state**, and it does by construction:
/// every question the two ask is a THRESHOLD test, a lower bound settles one
/// whenever it passes, and a bound that fails is recomputed exactly before the
/// verdict is taken. `due` stays the definition; the harness drives both after
/// every transition in the tree and panics on a disagreement.
///
/// What the cache buys is the reason it exists: `established` and
/// `bond_headroom` both read `seed_reach_minor`, which is a full pristine
/// max-flow cut, and an ordinary bonded transaction asked for one or two of
/// them on every single write.
pub fn due_with_cache(state: &crate::state::State, tx: &Tx, signers: &[Key], cache: &mut GateCache) -> Due {
    due_after(state, tx, signers, cache, &mut Batch::default())
}

/// `due_with_cache`, net of what `batch` has taken: each budget it reads is
/// read less what the envelopes already in the batch take of it, so the
/// answer is the one the gate gives once they have been charged. With an
/// empty batch every question is the ledger's own.
fn due_after(state: &crate::state::State, tx: &Tx, signers: &[Key], cache: &mut GateCache, batch: &mut Batch) -> Due {
    let multiple = bond_multiple(state, tx);
    if multiple <= 0.0 {
        return Due::Free;
    }
    let ids = payers(state, signers);
    let row = mirror_row(state, tx, signers);
    // **A forward nobody can vet is free and refused by `apply` for its
    // reason**: it has no signer to charge, the inbound row is charged only
    // for a forward that can apply, and a refusal of one that cannot keeps
    // nothing (`is_permissionless`), as a crank's does; the ingress screens
    // its evidence off the lock before it is here.
    if row.is_none() && matches!(tx, Tx::CorridorForward { .. }) {
        return Due::Free;
    }
    let Some(first) = ids.first().copied().or(row) else {
        return Due::Unpayable;
    };
    let bond = crate::state::State::to_minor(multiple * state.params.bond_unit());
    let rows = fresh_keys(state, tx);
    cache.rekey(state);
    // **The free allowance is not a per-key entitlement**, and it must not be.
    //
    // A per-key allowance is exactly the shape the free-signature bound
    // forbids, one layer down from credit: keys are free, so N keys carry N
    // allowances, and the ledger's write floor is `allowance x keys minted`
    // rather than anything an attacker had to earn. That is the same defect as
    // an unconditional starter credit, and it has the same answer — the
    // allowance goes to accounts the community has put something behind, and
    // to nobody else.
    //
    // A ring of free keys trading only with each other therefore writes
    // NOTHING: no signer has capacity, so no signer has headroom, so the gate
    // refuses. A newcomer trading with an established member writes normally,
    // billed to the member who chose to trade with them.
    //
    // **A transition that SEATS a row is bonded, never allowance-covered.**
    // The allowance is a rate: it refills every epoch, so what it can buy over
    // time is unbounded. A row is a stock: it is permanent, it is hashed into
    // the state root on every block, and nothing retires it. Letting the free
    // allowance pay for one makes the ledger's account table grow at
    // `allowance x established accounts` per epoch, and each new account is
    // itself established as soon as it settles anything — so one honest edge
    // of 100 behind one member produces 33 established accounts in the first
    // epoch and 1,089 in the second, a factor of 33 per epoch, for free.
    //
    // Bonding it does not make seating approvable and does not price a
    // newcomer out: the bond is reserved against the ESTABLISHED counterparty
    // who chose to trade with them, released on schedule, and credited to
    // nobody. What it does is make each row cost the one thing an attacker
    // cannot mint — headroom the community conferred.
    //
    // **A bond prices the WORK and not the ROW, and the two need separate
    // budgets.** Headroom refills every epoch, so what a bond buys over time is
    // unbounded; a row is permanent. Priced by headroom alone, a wash large
    // enough to leave the seated row a bond unit of its own after a tick of
    // decay makes that row a seater too and the count compounds — measured from
    // one honest edge of 500.00, rows held after six epochs: 91 for a wash of
    // 1.00, 20.00 or 40.00, all of it the operator's own linear rate, then 310
    // at 60.00 and 1,120 at 100.00, with the farm's gross cut as a SET still
    // that one edge. Nor does the establishment floor separate them: raising
    // `ESTABLISHED_FRACTION` tenfold leaves every one of those counts identical
    // and takes the established count to zero, because what it withholds is the
    // free allowance a seated row would hold and never the row.
    //
    // So the ROW carries a price of its own — `Due::Seat` below — one seat unit
    // of the sponsor's reach (`ParamKey::SeatFraction`), reserved on the stake graph and never released,
    // which is what makes it the price of a stock rather than of a rate.
    // **A mirror is paid by the corridor row first**, its free allowance and
    // then a bond on its headroom (and, for a newcomer, its reach), and by the
    // seller, the only signer, where the row cannot: the whole of what the row
    // can pay is tried before the seller is asked for anything. A refusal names
    // the first signer, never the row, whose counter nobody may arm.
    if let Some(row) = row {
        if let Some(due) = pick(state, tx, &[row], &[row], bond, rows, cache, batch) {
            return due;
        }
    }
    if let Some(due) = pick(state, tx, &ids, &ids, bond, rows, cache, batch) {
        return due;
    }
    if rows > 0 {
        Due::Seat { payer: first, bond, rows }
    } else {
        Due::Bond(first, bond)
    }
}

/// **The first of `ids` that can pay `tx`**, or nobody: the allowance or slot
/// where the transition seats nothing, the work bond and the seat where it
/// does, the work bond alone otherwise. `signers` are the ids that signed,
/// whose slot a self-act spends.
#[allow(clippy::too_many_arguments)]
fn pick(
    state: &crate::state::State,
    tx: &Tx,
    ids: &[MemberId],
    signed: &[MemberId],
    bond: u64,
    rows: u32,
    cache: &mut GateCache,
    batch: &mut Batch,
) -> Option<Due> {
    if rows == 0 {
        // **The seat slot: one self-act the seat paid for.** Spent by the
        // row's own key, on a transition about that row and nobody else,
        // BEFORE any co-signer is billed — and only where the row has no
        // allowance of its own, so a member the community has since backed
        // spends the budget that refills and keeps the one that does not.
        // Bounded by seats, which are bounded by the seed: N rows hold N
        // slots and no more, so it is a stock and never a rate.
        if let Some(subject) = self_act_subject(tx) {
            let own = signed.contains(&subject)
                && !batch.spent(subject).slot
                && state
                    .members
                    .get(&subject)
                    .is_some_and(|m| m.seat_slot && matches!(m.status, crate::types::MemberStatus::Active));
            if own && batch.free_remaining(state, subject, cache) == 0 {
                return Some(Due::Slot(subject));
            }
        }
        if let Some(&id) = ids.iter().find(|&&id| batch.free_remaining(state, id, cache) > 0) {
            return Some(Due::Allowance(id));
        }
    }
    // The first signer whose headroom covers the bond. When nobody's does, the
    // FIRST resolved member is named in the refusal — it is the one whose
    // `bond_denied_this_epoch` the gate sets, so the member the sanction
    // counter advances is a function of who signed and not of who was tried
    // last.
    if rows > 0 {
        // A seating trade asks BOTH budgets of one member, and the sponsor is
        // the first signer who holds both: a payer named on work headroom alone
        // would refuse a trade a co-signer could have seated. The seat reach is
        // asked exactly — `GateCache` memoises a lower bound on `seed_reach`,
        // and a seat lowers `seat_reach` without moving any of the three things
        // that key it, so a bound held there would go stale downward, which is
        // the one direction a memo may never err in.
        let payer = ids.iter().copied().find(|&id| {
            matches!(state.members.get(&id).map(|m| m.status), Some(crate::types::MemberStatus::Active))
                && batch.covers(state, id, bond, cache)
                && batch.can_seat(state, id, rows as u64)
        });
        // **Nobody who signed can seat it: a seller seats on its buyers'
        // reach.** Only for one row, named beside one Active member — the
        // party whose buyers are asked — and only after every signer was:
        // a signer who can pay always pays, so a draw never spends a seat a
        // co-signer offered.
        if payer.is_none() && rows == 1 {
            if let Some(party) = seating_party(state, tx) {
                if let Some(sponsor) = batch.drawn_sponsor(state, party) {
                    return Some(Due::Drawn { sponsor, party });
                }
            }
        }
        return payer.map(|payer| Due::Seat { payer, bond, rows });
    }
    ids.iter()
        .copied()
        .find(|&id| batch.covers(state, id, bond, cache))
        .map(|payer| Due::Bond(payer, bond))
}

/// **The one member a transition is about, and nobody else** — the row whose
/// seat slot may pay for it. `None` for a trade, a contract, a crank and a
/// guardian rotation, each of which names or is signed by somebody else, so
/// no member's slot is ever spent by another member's write.
pub(crate) fn self_act_subject(tx: &Tx) -> Option<MemberId> {
    match tx {
        Tx::RegisterGuardians { member, .. }
        | Tx::RotateVeto { member }
        | Tx::SetConsensusKey { member, .. }
        | Tx::Exit { member }
        | Tx::DeclareSeed { member, .. }
        | Tx::Assent { member, .. }
        | Tx::Stay { member } => Some(*member),
        Tx::ListBeneficiaries { supporter, .. } => Some(*supporter),
        Tx::ArbAttest { arbiter, .. } => Some(*arbiter),
        Tx::Propose { author, .. } => Some(*author),
        Tx::Withdraw { author, .. } => Some(*author),
        _ => None,
    }
}

/// **How many rows would this transition seat?** — in `0..=2`.
///
/// Only a trade can seat at all (`Party::Key` in a `Sale`, or the seller of a
/// corridor mirror); every other transition names members that already exist,
/// and a key that resolves to a member seats nothing.
///
/// A COUNT rather than a flag, because a trade may name two fresh keys under a
/// third established signer and each of them is a row. The work bond stays one
/// per transaction — a bond is charged per transaction and says nothing about
/// payload size — and the seat price is what bounds this payload: two rows
/// cost two seats of the sponsor's reach.
/// **Whether the free allowance can cover this transition at all**, which is
/// not the same question as whether the member has any allowance left.
///
/// A trade naming a key with no row seats one, and a seating due is priced as
/// a seat: `due_with_cache` consults the slot and the allowance only where
/// `rows == 0`. So a member holding every free action of the epoch is still
/// charged — and refused, if their reach will not carry it — for the one trade
/// that opens somebody else's account. A wallet reading `free_remaining` alone
/// promises them the write the ledger is about to refuse.
pub fn allowance_applies(state: &crate::state::State, tx: &Tx) -> bool {
    fresh_keys(state, tx) == 0
}

/// The one Active member a trade seating one row names beside the newcomer
/// — the seller whose buyers a draw is asked of. `None` for anything else.
fn seating_party(state: &crate::state::State, tx: &Tx) -> Option<MemberId> {
    let member = |p: &crate::types::Party| match p {
        crate::types::Party::Member(id) => state.members.get(id).map(|m| m.id),
        crate::types::Party::Key(k) => state.member_of_key(k),
    };
    let (a, b) = match tx {
        Tx::Sale { seller, buyer, .. } => (member(seller), member(buyer)),
        _ => return None,
    };
    let id = match (a, b) {
        (Some(id), None) | (None, Some(id)) => id,
        _ => return None,
    };
    state
        .members
        .get(&id)
        .filter(|m| matches!(m.status, crate::types::MemberStatus::Active))
        .map(|m| m.id)
}

/// **The corridor row a mirror is paid by first**, where the mirror can apply:
/// an open corridor, the number it is waiting for, the rate in force signed,
/// **and evidence that verifies** against the recorded set and names this send
/// for this seller, and every refusal of the dispatch that the state shows
/// (`corridor::vet_mirror`, the checks `apply` makes before it prices
/// anything). A mirror that is out of order, signed at another rate, carries
/// garbage or is refused at dispatch for its seat, its amount, its seller or
/// its term is refused whoever pays, so the row's allowance and headroom are
/// not spent on it: the seller who signed it bears it. **A suspended seller
/// pays its own mirror's charge where the mirror books a remainder**: whether
/// that is left an IOU, which it may not be, depends on the row's cover, which
/// the gate cannot see. A mirror that books nothing is the row's.
pub(crate) fn mirror_row(state: &crate::state::State, tx: &Tx, signers: &[Key]) -> Option<MemberId> {
    match tx {
        Tx::CorridorMirror { partner, n, evidence, seller, rate_ppb, maturity_epochs } => {
            crate::corridor::vet_mirror(state, partner, *n, *rate_ppb, evidence, seller, *maturity_epochs, signers)
                .ok()
                .filter(|v| !v.suspended)
                .map(|v| v.row)
        }
        // **A forward is paid by the inbound corridor row and by nobody
        // else**: it has no signer, so where the row cannot pay it is refused
        // at the gate, free for everybody, and the partner's send waits out
        // its wait there.
        Tx::CorridorForward { partner, n, evidence } => crate::corridor::vet_forward(state, partner, *n, evidence)
            .ok()
            .map(|(row, _, _, _)| row),
        _ => None,
    }
}

fn fresh_keys(state: &crate::state::State, tx: &Tx) -> u32 {
    let fresh = |p: &crate::types::Party| match p {
        crate::types::Party::Member(_) => 0,
        crate::types::Party::Key(k) => u32::from(state.member_of_key(k).is_none()),
    };
    match tx {
        // A repayment names two members, so a key with no row makes a sale an
        // ordinary one.
        Tx::Sale { seller, buyer, .. } => fresh(seller) + fresh(buyer),
        // A mirror seats the beneficiary's key where it has no row.
        Tx::CorridorMirror { seller, .. } => fresh(seller),
        _ => 0,
    }
}

/// **Has the community put anything behind this account?** — the qualification
/// the free allowance turns on, and the one the wallet must not re-derive from
/// a quantity beside it.
///
/// Read GROSS of live credit, and that is load-bearing: a residual reading
/// makes this a statement about how busy a member's backers are rather than
/// about whether they have any. Measured on that reading, at **20%** community
/// utilisation: one member drawing the seed member that reaches them takes a
/// second member's allowance from 32 to 0 — a member who has borrowed nothing
/// — and a community drawn to its ceiling refuses every `Sale` and a
/// newcomer's first trade alike with `ET-BND-001`, where a full ceiling
/// withholds COVER and not trade.
///
/// Read on the SEED's reach, which includes a member's own declared seed, so
/// a founding seed member qualifies with capacity zero — and a key nobody has
/// backed qualifies for nothing, which is the free-signature bound one layer
/// under credit.
///
/// **Or on the negative debt the member holds, at the same floor.** It is the
/// other half of what the write floor counts (`State::bond_headroom_minor`),
/// and the other thing a member can lose: it exists only where somebody drew
/// cover on real capacity, so a shop the seed does not reach but whose sales
/// were covered has something to lose, and a token wash has not — a dust-sized
/// balance is below the floor as a dust-sized reach is.
///
/// Served on `/member` so that the client asks the ledger's own question
/// instead of comparing `conferrable` against dust itself, which is the same
/// question against the wrong reading.
pub fn established(state: &crate::state::State, id: MemberId) -> bool {
    state
        .members
        .get(&id)
        .is_some_and(|m| matches!(m.status, crate::types::MemberStatus::Active))
        && has_something_to_lose(state, id)
}

/// **The floor `established` reads, whatever the member's status**: the
/// seed's reach or the negative debt held, at `ESTABLISHED_FRACTION` of
/// `v_base`. What a proposal asks of its author (`apply::propose`), where
/// whether the status admits the kind is `may_govern`'s question: a suspended
/// seed member puts its own reinstatement on the record on its seed.
pub fn has_something_to_lose(state: &crate::state::State, id: MemberId) -> bool {
    let Some(m) = state.members.get(&id) else { return false };
    let floor = crate::state::State::to_minor(state.params.v_base * ESTABLISHED_FRACTION);
    m.pos >= floor || state.seed_reach_minor_up_to(id, floor) >= floor
}

/// The share of `v_base` the seed must reach an account for before its
/// allowance opens.
///
/// **A dust floor over `conferrable` qualifies a wash trade.** One settlement
/// of 1.00 between two accounts writes a stake of 1.00, which is above dust, so
/// the account it seats is established and holds a full allowance the next
/// epoch — which it spends seating more of them. The floor has to be large
/// enough that a token trade does not clear it and small enough that a real
/// newcomer does: a twentieth of the denomination is one ordinary purchase.
///
/// Measured against SEED REACH rather than `conferrable`, for the reason
/// `bond_headroom` reads the same quantity: a declaration or a stake placed by
/// somebody the seed does not reach is standing the community never conferred,
/// and a floor over it is a floor an accomplice can manufacture. The negative
/// debt a member holds is held to the same floor, beside the reach.
pub const ESTABLISHED_FRACTION: f64 = 0.05;

/// **How many free transitions this member actually has left this epoch** —
/// which is zero for a member the allowance does not reach at all, not the
/// whole allowance minus nothing.
///
/// Split out of `due` so that the read surface and the gate cannot disagree.
/// `allowance - used`, with no test that the member qualifies, shows a member
/// whose backing has been withdrawn **32 of 32 free actions** in their own
/// wallet while `due` grants them none and every write comes back
/// `ET-BND-001`: measured, `conferrable` 2500 → 0 on the seed member's
/// withdrawal, `bond_headroom` 2500 → 0, `free_remaining` still 32.
///
/// That is the allowance cliff, and the client could not warn about it because
/// the figure it had said there was nothing to warn about. A view reporting a
/// quantity the ledger does not honour is read as a promise, exactly like a
/// view describing a mechanism the chain does not run.
///
/// **The qualification is `established`, which is that same reading taken
/// GROSS of live credit.** A residual one makes the free allowance a statement
/// about how busy a member's backers are: 32 → 0 at **20%** community
/// utilisation, for a member who has borrowed nothing and done nothing. The
/// cliff this function is written for is real; a second cliff under a member
/// who was never at their own limit is not.
pub fn free_remaining(state: &crate::state::State, id: MemberId) -> u32 {
    let Some(m) = state.members.get(&id) else { return 0 };
    // The default condition has to be stated, because the qualification above
    // is gross: a defaulter whose debt consumed everything behind them would
    // otherwise keep a full allowance every epoch for as long as their stakes
    // take to decay.
    // **A default consuming the defaulter's standing IS the sanction**, and the
    // recovery path does not need the allowance to stay open — a repaying
    // `Sale` and `Exit` are priced at zero, and `due` answers
    // `Free` from the schedule before it asks who would pay.
    if !established(state, id) || m.rep.open_default > state.params.dust_minor() {
        return 0;
    }
    state.params.bond_free_allowance.saturating_sub(m.bond_free_used)
}

/// Would the gate admit this transition right now? Read-only.
///
/// Advisory wherever it is used outside `apply`: a node screens against the
/// state IT holds, and two honest nodes at different heights can legitimately
/// disagree at the margin. That is exactly why this must never become a
/// block-validity rule — nodes voting on a headroom reading would fork on a
/// disagreement that is not a fault. Screening drops a transaction from a
/// local mempool or a proposal; only `apply` decides.
pub fn admits(state: &crate::state::State, tx: &Tx, signers: &[Key]) -> bool {
    admits_with_cache(state, tx, signers, &mut GateCache::default())
}

/// `admits`, over the gate's memo, so admitting a transaction costs what
/// applying it costs rather than a fresh cut per signer. A node's ingress
/// asks it with the reason (`screen_with_cache`), and its proposer net of
/// the batch it is building (`admit_to_batch`).
pub fn admits_with_cache(state: &crate::state::State, tx: &Tx, signers: &[Key], cache: &mut GateCache) -> bool {
    screen_with_cache(state, tx, signers, cache).is_ok()
}

/// **The screen, with the reason it refuses**: the code `apply`'s gate
/// (`apply::bond_gate`) refuses the same transition with on this state, in
/// its order — status, then the work bond, then the seat — and nothing
/// written. `admits_with_cache` is this function's `is_ok`, so what the node
/// tells a member it refused at the ingress is the screen that refused it,
/// never a second reading beside it.
pub fn screen_with_cache(
    state: &crate::state::State,
    tx: &Tx,
    signers: &[Key],
    cache: &mut GateCache,
) -> crate::errors::Res<()> {
    screen_after(state, tx, signers, cache, &mut Batch::default()).map(|_| ())
}

/// `screen_with_cache` net of what `batch` has taken (`due_after`), with the
/// answer it admits on, which is what the batch then takes.
fn screen_after(
    state: &crate::state::State,
    tx: &Tx,
    signers: &[Key],
    cache: &mut GateCache,
    batch: &mut Batch,
) -> crate::errors::Res<Due> {
    use crate::errors::{Error, ET_BOND_EXHAUSTED, ET_BOND_NO_PAYER, ET_BOND_SEAT_UNBACKED, ET_BOND_STATUS};
    let active = |payer: MemberId| {
        matches!(state.members.get(&payer).map(|m| m.status), Some(crate::types::MemberStatus::Active))
    };
    let due = due_after(state, tx, signers, cache, batch);
    match due {
        Due::Free | Due::Allowance(_) | Due::Slot(_) => Ok(due),
        // `due_with_cache` already found the first signer whose headroom
        // covers this, exactly; when none did it named the first, whose
        // headroom is then known not to. Asking again through the cache is
        // therefore the same question with the same answer, and never a
        // stale one. A budget zeroed by STATUS is named as the gate names it.
        Due::Bond(payer, bond) => {
            if batch.covers(state, payer, bond, cache) {
                Ok(due)
            } else if !active(payer) {
                Err(Error(ET_BOND_STATUS))
            } else {
                Err(Error(ET_BOND_EXHAUSTED))
            }
        }
        // Both budgets, for the payer `due_with_cache` named. This is what the
        // ingress, the pre-vote screen and commit each ask, so the three
        // answers stay one function of committed state.
        Due::Seat { payer, bond, rows } => {
            if !active(payer) {
                Err(Error(ET_BOND_STATUS))
            } else if !batch.covers(state, payer, bond, cache) {
                Err(Error(ET_BOND_EXHAUSTED))
            } else if !batch.can_seat(state, payer, rows as u64) {
                Err(Error(ET_BOND_SEAT_UNBACKED))
            } else {
                Ok(due)
            }
        }
        // `due_with_cache` named this buyer only after its reach carried the
        // draw on this very state.
        Due::Drawn { .. } => Ok(due),
        Due::Unpayable => Err(Error(ET_BOND_NO_PAYER)),
    }
}

/// **Would the gate admit `tx` once everything `batch` holds is charged?**
/// Where it would, `batch` takes what the gate will charge for it: what a
/// proposer asks of each envelope it puts in a block, in block order
/// (`serve::core::NodeCore::proposable_batch` in the node). Advisory, as
/// `admits_with_cache` is.
pub fn admit_to_batch(
    state: &crate::state::State,
    tx: &Tx,
    signers: &[Key],
    cache: &mut GateCache,
    batch: &mut Batch,
) -> bool {
    match screen_after(state, tx, signers, cache, batch) {
        Ok(due) => batch.take(state, tx, due),
        Err(_) => false,
    }
}

/// **What the envelopes already in a block batch take from their payers**,
/// so a proposer screens each next one on what they leave
/// (`admit_to_batch`).
///
/// Screened alone against the ledger as it stands, every envelope a payer
/// queues passes on a budget that covers one of them: `apply` charges each
/// in block order and refuses every one past the budget. A batch of those
/// is full at the bytes and signatures a block may carry and holds back the
/// envelopes behind it that the block would have taken, for as long as the
/// payer keeps its queue topped up; and a seat refused at the gate charges
/// nothing at all. So the batch keeps, per member, what the gate will
/// charge for each envelope it has taken — an allowance slot, the seat
/// slot, a bond, a seat — and asks the gate's own questions net of it:
/// `due_with_cache` and `screen_with_cache` are the same two functions
/// asked with an empty batch.
///
/// **A tally, never the batch applied to a copy.** The batch is built under
/// the node lock, where a copy of the ledger is paid once a generation and
/// never per call, and applying it would run every transition of the block
/// twice on the proposer. What the gate charges, the tally holds exactly. Of
/// what dispatch writes, what lowers a payer's budget on an ordinary write
/// is a purchase booking its buyer's debt or spending its negative debt, at
/// most its amount off the buyer's headroom (what nets takes nothing), so
/// the tally takes the whole amount. Seats are a flow, and two sponsors
/// behind one arc share it, so the seat maps are copied once a batch, at the
/// first seat it takes — the maps only, as a two-row seat copies them at the
/// gate — and each seat is reserved on the copy as `reserve_seat` takes it
/// on the ledger. A lower bound on a cut less an exact tally is a lower
/// bound on what is left, so the gate's memo is read as before
/// (`GateCache`).
///
/// A batch is about the one state its envelopes are screened against, and
/// is built anew for every proposal. Advisory, as the screens it extends:
/// what the tally does not follow — a receipt raising a seller's headroom, a
/// purchase that nets, a status or a seed another transition moves — is a
/// disagreement between a screen and the gate like any other, and `apply`
/// re-checks. No validity rule reads it.
#[derive(Clone, Debug, Default)]
pub struct Batch {
    spent: BTreeMap<MemberId, Spent>,
    /// The seat maps with every seat the batch took reserved on them, copied
    /// at its first; `None` until then, and the ledger's own maps are read.
    seats: Option<(flow::Reservations, flow::Committed)>,
    /// `(buyer, seller)`: a seat the batch drew on a buyer for a seller,
    /// which `Member.drawn` records only at apply.
    drawn: BTreeSet<(MemberId, MemberId)>,
    /// What the batch read of each member's reach: the figure, and whether
    /// it is the reach whole (a read that came back under its limit). Exact
    /// for the batch, whose state does not move under it, and never past it:
    /// the memo keeps only the bound.
    measured: BTreeMap<MemberId, (u64, bool)>,
}

/// What a batch has taken from one member.
#[derive(Clone, Copy, Debug, Default)]
struct Spent {
    /// Free-allowance slots (`Due::Allowance`).
    allowance: u32,
    /// The one self-act its seat paid for (`Due::Slot`).
    slot: bool,
    /// Headroom: the bonds charged to it and the amounts it buys.
    headroom: u64,
    /// Seats drawn on it for sellers it owes (`Due::Drawn`).
    drawn: u64,
}

impl Batch {
    fn spent(&self, id: MemberId) -> Spent {
        self.spent.get(&id).copied().unwrap_or_default()
    }

    /// Whether `id`'s headroom less what the batch took covers `bond`: the
    /// memo's bound where it passes, and otherwise whether the reach is what
    /// the bond needs (`State::headroom_needs`), as every threshold the gate
    /// asks ([`Batch::reaches`]).
    fn covers(&mut self, state: &crate::state::State, id: MemberId, bond: u64, cache: &mut GateCache) -> bool {
        let spent = self.spent(id).headroom;
        if headroom_cached(state, id, cache).saturating_sub(spent) >= bond {
            return true;
        }
        match state.headroom_needs(id, spent, bond) {
            Some(need) => self.reaches(state, id, need, cache),
            None => false,
        }
    }

    /// `established`, answered by the memo's bound where it passes and by a
    /// read up to the floor where it does not ([`Batch::reaches`]). The
    /// negative debt held is exact state, asked before any read.
    fn established(&mut self, state: &crate::state::State, id: MemberId, cache: &mut GateCache) -> bool {
        let Some(m) = state.members.get(&id) else { return false };
        if !matches!(m.status, crate::types::MemberStatus::Active) {
            return false;
        }
        let floor = crate::state::State::to_minor(state.params.v_base * ESTABLISHED_FRACTION);
        m.pos >= floor || self.reaches(state, id, floor, cache)
    }

    /// **Whether `id`'s reach is at least `need`**, read only as far as the
    /// question asks: the memo's bound where it carries it; the batch's own
    /// read where that does, or is the reach whole and does not; else a read
    /// up to `need`, or up to twice the batch's last read where that is more,
    /// so the reads one member takes in a batch whose tally keeps raising what
    /// it needs grow geometrically and are few. A read that comes back under
    /// its limit is the reach itself, and the batch's answer for every later
    /// envelope: the state does not move under a batch. In the node's probe of
    /// 512 envelopes queued on headroom for one
    /// (`a_payers_budget_carries_its_envelopes_into_a_batch_once`), a read per
    /// envelope cost a proposal 2,560 cuts.
    fn reaches(&mut self, state: &crate::state::State, id: MemberId, need: u64, cache: &mut GateCache) -> bool {
        if cache.bound(id) >= need {
            return true;
        }
        let held = match self.measured.get(&id) {
            Some(&(v, _)) if v >= need => return true,
            Some(&(_, true)) => return false,
            Some(&(v, false)) => v,
            None => 0,
        };
        let limit = need.max(held.saturating_mul(2));
        let v = cache.read(state, id, limit);
        self.measured.insert(id, (v, v < limit));
        v >= need
    }

    /// `free_remaining` less the slots the batch took, over `established`.
    fn free_remaining(&mut self, state: &crate::state::State, id: MemberId, cache: &mut GateCache) -> u32 {
        let Some(m) = state.members.get(&id) else { return 0 };
        if !self.established(state, id, cache) || m.rep.open_default > state.params.dust_minor() {
            return 0;
        }
        state
            .params
            .bond_free_allowance
            .saturating_sub(m.bond_free_used)
            .saturating_sub(self.spent(id).allowance)
    }

    /// `State::can_seat_minor` on what the batch's seats leave.
    fn can_seat(&self, state: &crate::state::State, id: MemberId, rows: u64) -> bool {
        match &self.seats {
            None => state.can_seat_minor(id, rows),
            Some((reserved, committed)) => state.can_seat_on((reserved, committed), id, rows),
        }
    }

    /// `State::drawn_sponsor` on what the batch's seats and draws leave: a
    /// buyer it drew for this seller is passed over, and one it drew for
    /// another carries that draw.
    fn drawn_sponsor(&self, state: &crate::state::State, party: MemberId) -> Option<MemberId> {
        match &self.seats {
            None => state.drawn_sponsor(party),
            Some((reserved, committed)) => state
                .draw_candidates_except(party, |buyer| self.drawn.contains(&(buyer, party)))
                .into_iter()
                .find(|&buyer| state.can_draw_on((reserved, committed), buyer, self.spent(buyer).drawn)),
        }
    }

    /// Reserve `rows` seats on `sponsor` on the batch's copy of the seat maps,
    /// made here at the first. All or none.
    fn take_seats(&mut self, state: &crate::state::State, sponsor: MemberId, rows: u64) -> bool {
        let (reserved, committed) = self
            .seats
            .get_or_insert_with(|| ((*state.seat_reserved).clone(), state.seat_committed.clone()));
        let mut held = Vec::new();
        for _ in 0..rows {
            match state.reserve_seat_on(reserved, committed, sponsor) {
                Some(h) => held.push(h),
                None => {
                    for h in &held {
                        flow::release(reserved, committed, h);
                    }
                    return false;
                }
            }
        }
        true
    }

    /// Take what the gate charges for `tx` on the answer it was admitted on,
    /// and what a purchase books on its buyer. `false`, taking nothing, where
    /// a seat the screen found room for does not fit the copy: the screen
    /// asked the same copy for the same sequence of holds, so that is a
    /// screen and a take that disagree, and the envelope stays out.
    fn take(&mut self, state: &crate::state::State, tx: &Tx, due: Due) -> bool {
        match due {
            Due::Free | Due::Unpayable => {}
            Due::Allowance(id) => self.spent.entry(id).or_default().allowance += 1,
            Due::Slot(id) => self.spent.entry(id).or_default().slot = true,
            Due::Bond(id, bond) => {
                let spent = self.spent.entry(id).or_default();
                spent.headroom = spent.headroom.saturating_add(bond);
            }
            Due::Seat { payer, bond, rows } => {
                if !self.take_seats(state, payer, rows as u64) {
                    return false;
                }
                let spent = self.spent.entry(payer).or_default();
                spent.headroom = spent.headroom.saturating_add(bond);
            }
            Due::Drawn { sponsor, party } => {
                if !self.take_seats(state, sponsor, 1) {
                    return false;
                }
                self.drawn.insert((sponsor, party));
                self.spent.entry(sponsor).or_default().drawn += 1;
            }
        }
        if let Tx::CorridorSend { sender, amount, .. } = tx {
            if state.members.contains_key(sender) {
                let spent = self.spent.entry(*sender).or_default();
                spent.headroom = spent.headroom.saturating_add(crate::state::State::to_minor(*amount));
            }
        }
        if let Tx::Sale { buyer, amount, .. } = tx {
            let buyer = match buyer {
                crate::types::Party::Member(id) => state.members.contains_key(id).then_some(*id),
                crate::types::Party::Key(k) => state.member_of_key(k),
            };
            if let Some(id) = buyer {
                let spent = self.spent.entry(id).or_default();
                spent.headroom = spent.headroom.saturating_add(crate::state::State::to_minor(*amount));
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::State;
    use crate::types::Party;

    fn every_tx() -> Vec<Tx> {
        vec![
            Tx::RegisterGuardians { member: 0, guardians: vec![], threshold: 1, veto_window_epochs: 1 },
            Tx::RotateRequest { member: 0, new_keys: vec![] },
            Tx::RotateVeto { member: 0 },
            Tx::RotateFinalize { member: 0 },
            Tx::DeclareSeed { member: 0, seed: 1.0 },
            Tx::Exit { member: 0 },
            Tx::ListBeneficiaries { supporter: 0, entries: vec![] },
            Tx::Sale {
                seller: Party::Member(0),
                buyer: Party::Member(1),
                amount: 1.0,
                maturity_epochs: 1,
                arb: None,
                offline: None,
            },
            Tx::Sale {
                seller: Party::Member(0),
                buyer: Party::Member(1),
                amount: 1.0,
                maturity_epochs: 0,
                arb: None,
                offline: None,
            },
            Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Member(0),
                amount: 1.0,
                maturity_epochs: 1,
                arb: None,
                offline: None,
            },
            Tx::Extend { contract: 0, new_maturity_epoch: 1 },
            Tx::MarkExpired { contract: 0 },
            Tx::ArbAttest { contract: 0, arbiter: 0, amount: 1.0 },
            Tx::Propose { author: 0, kind: crate::types::ProposalKind::Suspend { member: 1 } },
            Tx::Assent { member: 0, proposal: 0 },
            Tx::ForfeitBonds { member: 0 },
        ]
    }

    /// The schedule is total and non-negative: every variant of the alphabet
    /// is priced, so adding a transaction without pricing it cannot compile
    /// past `bond_multiple`'s exhaustive match.
    #[test]
    fn every_transition_class_is_priced_and_non_negative() {
        for tx in every_tx() {
            assert!(bond_multiple(&State::default(), &tx) >= 0.0, "negative bond for {tx:?}");
        }
    }

    /// The load-bearing exemption: the recovery path must never carry a bond,
    /// or a member whose capacity is consumed by an open default could not
    /// afford to repay it and the default would become absorbing.
    ///
    /// `DeclareSeed` belongs here for the same reason pointed the other way:
    /// a seed member must never be priced out of reducing what they stand
    /// behind, which is already floored at the committed flow.
    #[test]
    fn the_recovery_path_is_free() {
        // A real seed member, because "reducing what you stand behind" is a
        // statement about a direction and needs something to reduce FROM.
        let mut st = State::default();
        st.add_seed_member(vec![[1u8; 32]], 2500.0).expect("founding seed member");
        // A repayment is free too, but whether a sale is one is read off the
        // book (`sale::repays`); `tests/bonds.rs` holds it on a real debt.
        let free = [
            Tx::Exit { member: 0 },
            Tx::DeclareSeed { member: 0, seed: 0.0 },
            Tx::DeclareSeed { member: 0, seed: 2400.0 },
        ];
        for tx in free {
            assert_eq!(bond_multiple(&st, &tx), 0.0, "recovery transition must be free: {tx:?}");
        }
        // A lowering by less than a `MAX_INSTALLMENTS`th is a free durable
        // write, and is priced.
        assert!(
            bond_multiple(&st, &Tx::DeclareSeed { member: 0, seed: 2499.99 }) > 0.0,
            "a lowering by less than a step must be bonded"
        );
        // The other direction is not the recovery path and is priced, or it is
        // an unlimited free write channel.
        assert!(
            bond_multiple(&st, &Tx::DeclareSeed { member: 0, seed: 2500.01 }) > 0.0,
            "raising a seed must be bonded"
        );
        assert!(
            bond_multiple(&st, &Tx::DeclareSeed { member: 0, seed: 2500.0 }) > 0.0,
            "and so must re-declaring the same figure, which shrinks nothing"
        );
    }

    /// Permanent, non-reclaimable state growth costs strictly more than an
    /// ordinary transition.
    ///
    /// There is no account-creation transition to sit at the top of this
    /// ladder: a row is seated by the trade that names it, at the trade's own
    /// price, and what bounds creation is that somebody with standing had to
    /// pay for the write at all. So what is left to order here is governance
    /// against ordinary traffic.
    #[test]
    fn permanent_state_growth_costs_more_than_ordinary_traffic() {
        let ordinary = bond_multiple(
            &State::default(),
            &Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Member(0),
                amount: 1.0,
                maturity_epochs: 1,
                arb: None,
                offline: None,
            },
        );
        let propose = bond_multiple(
            &State::default(),
            &Tx::Propose { author: 0, kind: crate::types::ProposalKind::Suspend { member: 1 } },
        );
        assert!(propose > ordinary, "a permanent proposal must outprice a contract: {propose} vs {ordinary}");
    }

    /// The zero-amount classes are exactly the spam vector an ad-valorem fee
    /// would have missed: they must be priced by CLASS, not by amount.
    #[test]
    fn amountless_growing_transitions_still_carry_a_bond() {
        let amountless = [
            Tx::RotateRequest { member: 0, new_keys: vec![] },
            Tx::ListBeneficiaries { supporter: 0, entries: vec![] },
        ];
        for tx in amountless {
            assert!(bond_multiple(&State::default(), &tx) > 0.0, "amountless transition must still be bonded: {tx:?}");
        }
    }

    /// A community of one seed member, one member they back, and one stranger.
    fn three() -> (State, [u8; 32], [u8; 32], [u8; 32]) {
        let (uk, bk, sk) = ([1u8; 32], [2u8; 32], [3u8; 32]);
        let mut st = State::default();
        let u = st.add_seed_member(vec![uk], 2500.0).expect("seed_member");
        let backed = st.new_account(vec![bk]);
        st.new_account(vec![sk]);
        let conf = st.conferrable_minor(u);
        st.record_stake(u, backed, crate::state::State::to_minor(2500.0), conf);
        (st, uk, bk, sk)
    }

    /// **The spam floor is zero.** A ring of free keys trading only with each
    /// other writes nothing at all: no signer has capacity, so no signer has
    /// headroom, so the gate refuses every bonded class.
    ///
    /// A per-key free allowance is the free-signature bound's own defect one
    /// layer down — keys are free, so N keys carry N allowances and the
    /// ledger's write floor is a quantity nobody had to earn.
    #[test]
    fn free_keys_get_no_free_writes() {
        let mut st = State::default();
        let (a, b) = ([9u8; 32], [8u8; 32]);
        st.new_account(vec![a]);
        st.new_account(vec![b]);
        let tx = Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 1.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        };
        assert!(!admits(&st, &tx, &[a, b]), "an unbacked ring must not be able to write");
        match due(&st, &tx, &[a, b]) {
            Due::Bond(_, bond) => assert!(bond > 0),
            other => panic!("a zero-capacity payer must be billed, not waved through: {other:?}"),
        }
    }

    /// And the newcomer's genuine first trade still goes through, billed to
    /// the established member who chose to trade with them. That is the same
    /// cost §Recourse already names — somebody must take a first risk on a newcomer —
    /// priced at one refundable bond instead of nothing.
    #[test]
    fn an_established_member_carries_a_newcomers_first_trade() {
        let (st, _uk, bk, sk) = three();
        let tx = Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(2),
            amount: 10.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        };
        assert!(admits(&st, &tx, &[bk, sk]), "a backed counterparty must be able to carry the newcomer");
        assert_eq!(due(&st, &tx, &[bk, sk]), Due::Allowance(1), "and the bill lands on them, not the stranger");
    }

    /// The bill must be a function of WHO signed, never of how the envelope
    /// was laid out. Envelope order is chosen by whoever assembles the
    /// transaction, and the digest co-signers verify excludes `signers`, so an
    /// order-dependent rule let a counterparty place the victim first and bill
    /// them for the whole exchange — arming the permissionless `ForfeitBonds`
    /// crank against a member who never submitted anything.
    #[test]
    fn the_bonded_party_does_not_depend_on_signer_order() {
        let (st, uk, bk, sk) = three();
        let tx = dud();
        let expected = bonded_party(&st, &tx, &[uk, bk, sk]);
        assert!(expected.is_some());
        for order in [[sk, bk, uk], [bk, sk, uk], [uk, sk, bk], [bk, uk, sk]] {
            assert_eq!(bonded_party(&st, &tx, &order), expected, "the payer must not move with the envelope");
        }
        // An unknown key is skipped rather than billed, wherever it sits.
        assert_eq!(bonded_party(&st, &tx, &[[77u8; 32], bk]), Some(1));
        assert_eq!(bonded_party(&st, &tx, &[]), None);
        assert_eq!(bonded_party(&st, &tx, &[[77u8; 32]]), None);
    }

    /// A transition that is always priced and always fails on its own merits,
    /// for the probes that are about WHO pays rather than about what for.
    fn dud() -> Tx {
        Tx::Extend { contract: u64::MAX, new_maturity_epoch: 9_999 }
    }

    /// **The first signer in canonical order who can pay, pays.** Not whoever
    /// holds the most headroom: ranking two signers needs both headrooms
    /// exactly, and a lower bound cannot rank — which is what would put the
    /// gate's cut beyond a memo.
    #[test]
    fn the_first_signer_who_can_pay_pays() {
        let (st, uk, bk, _sk) = three();
        // Member 0 is the seed member and member 1 the backed member; both
        // hold an allowance, and 0 is first in canonical order.
        assert_eq!(due(&st, &dud(), &[uk, bk]), Due::Allowance(0));
        assert_eq!(due(&st, &dud(), &[bk, uk]), Due::Allowance(0), "and envelope order does not move it");
    }

    /// **A co-signer with headroom still pays when the first has none**, which
    /// is the property the old max-by rule existed for: a newcomer's first
    /// trade is billed to the established member who chose to make it.
    #[test]
    fn a_co_signer_with_headroom_still_pays_when_the_first_has_none() {
        let mut st = State::default();
        let (bk, sk) = ([1u8; 32], [2u8; 32]);
        // Member 0 is the stranger — first in canonical order, and backed by
        // nobody — and member 1 the seed member who can carry the trade.
        st.new_account(vec![sk]);
        st.add_seed_member(vec![bk], 2500.0).expect("seed_member");
        assert_eq!(free_remaining(&st, 0), 0, "the stranger has no allowance");
        assert_eq!(due(&st, &dud(), &[sk, bk]), Due::Allowance(1), "so the bill lands on the member who can pay");
    }

    /// And when NOBODY can pay, the refusal names the first — the member whose
    /// saturation counter the gate advances, so that too is a function of who
    /// signed.
    #[test]
    fn a_refusal_names_the_first_signer() {
        let mut st = State::default();
        let (a, b) = ([9u8; 32], [8u8; 32]);
        st.new_account(vec![a]);
        st.new_account(vec![b]);
        match due(&st, &dud(), &[b, a]) {
            Due::Bond(payer, _) => assert_eq!(payer, 0, "canonical order, not envelope order"),
            other => panic!("a ring with nothing behind it must be billed and refused: {other:?}"),
        }
    }

    /// **The memo never changes a verdict.** Every threshold it answers from a
    /// bound it also answers exactly when the bound fails, so the two forms
    /// agree on every state — here across an epoch boundary, which is one of
    /// the three things that can lower a cut.
    #[test]
    fn the_gate_memo_agrees_with_the_definition_across_a_decay() {
        let (mut st, uk, bk, sk) = three();
        let mut cache = GateCache::default();
        let tx = dud();
        for epoch in 0..4u64 {
            st.begin_block(edet_kernel::constants::epoch_start(epoch));
            for signers in [vec![uk], vec![bk], vec![sk], vec![uk, bk, sk]] {
                assert_eq!(
                    due_with_cache(&st, &tx, &signers, &mut cache),
                    due(&st, &tx, &signers),
                    "the memo changed a verdict at epoch {epoch}"
                );
            }
        }
    }

    /// **A bonded write reads the reach only as far as its bond needs.** A
    /// sale its seller pays a bond for, with no allowance anywhere and a cold
    /// memo: the gate asks whether the seller's headroom covers the bond and
    /// the charge asks it again, each a threshold, so neither reads the
    /// seller's reach whole, which is a maximum flow over the ledger.
    ///
    /// Mutation that bites: answer the gate's or the charge's threshold off
    /// `State::seed_reach_minor`; the sale reads a reach with no limit.
    #[test]
    fn a_bonded_write_reads_no_reach_whole() {
        let (mut st, _uk, bk, sk) = three();
        st.params.bond_free_allowance = 0;
        let mut cache = GateCache::default();
        crate::state::REACH_CUTS.with(|c| c.set(0));
        let tx = Tx::Sale {
            seller: crate::types::Party::Member(1),
            buyer: crate::types::Party::Member(2),
            amount: 1.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        };
        let not_after = st.epoch + 5;
        crate::apply::apply_with_cache(&mut st, tx, [7u8; 32], not_after, &[bk, sk], 0, &mut cache)
            .expect("a bonded sale");
        assert!(st.members[&1].bonds.values().sum::<u64>() > 0, "the seller paid a bond");
        assert_eq!(crate::state::REACH_CUTS.with(|c| c.get()), 0, "and no reach was read whole");
    }

    /// **An ordinary bonded transaction computes no cut** once the memo is
    /// warm, which is the whole reason it exists: `established` and
    /// `bond_headroom` both read a full pristine max-flow.
    ///
    /// Mutation that bites: key the memo on something that moves with ordinary
    /// traffic — the member count, say — and every call recomputes.
    #[test]
    fn a_warm_gate_memo_computes_no_cut() {
        let (st, uk, bk, sk) = three();
        let mut cache = GateCache::default();
        let tx = dud();
        for signers in [vec![uk], vec![bk], vec![sk]] {
            let _ = due_with_cache(&st, &tx, &signers, &mut cache);
        }
        let warm = cache.queries();
        assert!(warm > 0, "the first reads must have computed something");
        for _ in 0..20 {
            let _ = due_with_cache(&st, &tx, &[uk, bk, sk], &mut cache);
        }
        assert_eq!(cache.queries(), warm, "twenty more transitions inside one epoch must compute no cut");
    }

    /// **A stale bound below the bond is recomputed, never refused.**
    ///
    /// A stake RAISES a cut, and nothing about raising one invalidates a lower
    /// bound — so the memo legitimately holds a value below the truth for as
    /// long as a member keeps trading. Refusing on that would be a censorship
    /// channel keyed on how long ago somebody last settled: the longer you
    /// trade without an epoch boundary, the more of your own headroom the node
    /// cannot see.
    ///
    /// Mutation that bites: drop the `|| headroom_exact(...)` fallback in
    /// `due_with_cache`, and this member is billed a bond their headroom
    /// covers and refused for one it does not.
    #[test]
    fn a_stale_bound_below_the_bond_is_recomputed_not_refused() {
        let mut st = State::default();
        // Member 0 seeds; 1 and 2 both sign. Member 1 is ESTABLISHED but
        // drawn almost to their limit, which is the state that makes the
        // headroom test — rather than the establishment test — the one the
        // bound decides.
        let (uk, first, second) = ([1u8; 32], [2u8; 32], [3u8; 32]);
        st.add_seed_member(vec![uk], 2500.0).expect("seed_member");
        st.new_account(vec![first]);
        st.new_account(vec![second]);
        st.place_stake(0, 1, 100.0);
        st.place_stake(0, 2, 500.0);
        st.members.get_mut(&1).expect("member 1").debt_out = 9_500;
        st.params.bond_free_allowance = 0;

        // The memo learns member 1's reach while it is 10,000 minor against a
        // debt of 9,500 — established, and five hundred short of the bond.
        let mut cache = GateCache::default();
        let tx = dud();
        let signers = [first, second];
        assert_eq!(due_with_cache(&st, &tx, &signers, &mut cache), Due::Bond(2, 1_000));
        let stored = cache.queries();
        assert!(stored > 0);

        // Then a settlement stakes the seed member's whole seed on member 1,
        // in the same epoch. A stake RAISES a cut, so nothing invalidates the
        // memo — and the bound it holds is now far below the truth.
        st.place_stake(0, 1, 2000.0);
        assert!(st.bond_headroom_minor(1) >= 2_000, "the stake is real");
        assert_eq!(
            due_with_cache(&st, &tx, &signers, &mut cache),
            due(&st, &tx, &signers),
            "a bound that fails must be recomputed, not skipped over: member 1 is first in canonical order and \
             can now pay, so the bill is theirs"
        );
        assert!(cache.queries() > stored, "and recomputing is what it costs");
        assert!(
            admits_with_cache(&st, &tx, &signers, &mut cache),
            "and a stale bound must never turn into a refusal — that would be a censorship channel keyed on how \
             long ago somebody last settled"
        );
    }

    /// And the three things that CAN lower a cut throw it away.
    #[test]
    fn decay_a_lowered_seed_and_a_rescale_each_invalidate_the_memo() {
        let tx = dud();
        for change in 0..3 {
            let (mut st, uk, _bk, _sk) = three();
            let mut cache = GateCache::default();
            let _ = due_with_cache(&st, &tx, &[uk], &mut cache);
            let warm = cache.queries();
            match change {
                0 => st.begin_block(edet_kernel::constants::epoch_start(1)),
                1 => {
                    st.seed_members.insert(0, 1);
                }
                _ => st.rescale(0.5),
            }
            let _ = due_with_cache(&st, &tx, &[uk], &mut cache);
            assert!(cache.queries() > warm, "change {change} must invalidate the memo");
        }
    }
}
