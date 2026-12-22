//! State objects.

use std::collections::{BTreeMap, BTreeSet};

use edet_kernel::flow;

pub type MemberId = u64;
pub type ContractId = u64;
pub type ProposalId = u64;
pub type Key = [u8; 32];

/// There is no admission ladder. An account exists as soon as a key signs,
/// and it is worth exactly what the community has staked on it — which for a
/// key that has done nothing is zero, by arithmetic rather than by rule.
///
/// What remains is the governance sanction and the member's own withdrawal.
/// Neither is a tier: `Active` is the resting state of every account that has
/// not been suspended or left.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MemberStatus {
    Active,
    Suspended,
    Exited,
}

/// A party to a trade: an account that already exists, or the key of one that
/// comes into existence here.
///
/// **A row is seated by a trade, and there is no creation transition.** A
/// transition of its own would have to be unbonded — a key nobody knows has no
/// headroom, and charging for creation would need somebody's permission, which
/// §Model refuses — and an unbonded transition is bounded by nothing, so it
/// would need a ledger-wide per-epoch counter. That counter is a censorship
/// lever rather than a quota: an attacker holding no standing at all takes the
/// whole 1024 in one epoch for a bond spend of zero, and every honest newcomer
/// is refused until the boundary.
///
/// Naming the key inside a BONDED transition closes that and the storage term
/// together, because a row then only ever appears alongside a write somebody
/// paid for — and creation stays unapprovable, because nobody decides whether
/// the row appears: the trade does.
///
/// **Why the ids stay.** A member's keys move (`RotateFinalize` retires the old
/// ones), so a key is a name that can go stale while a member id never does.
/// A client that has resolved a counterparty names them by id; naming a key is
/// the deliberate statement "this is a new account if it is not one already",
/// which is exactly the case `/whois` answers `null` for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum Party {
    Member(MemberId),
    Key(Key),
}

impl From<MemberId> for Party {
    fn from(id: MemberId) -> Self {
        Party::Member(id)
    }
}

impl From<Key> for Party {
    fn from(key: Key) -> Self {
        Party::Key(key)
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct GuardianConfig {
    pub guardians: BTreeSet<MemberId>,
    pub threshold: u32,
    pub veto_window_epochs: u64,
}

/// A guardian rotation waiting out its veto window. A veto deletes it rather
/// than marking it: a marked request was a precondition the free veto could
/// consume again, and a durable replay id each time.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct PendingRotation {
    pub new_keys: Vec<Key>,
    pub opened_epoch: u64,
}

/// **The last guardian rotation that moved an account's keys**: the epoch it
/// was asked for in and the keys it retired (`apply::rotate_finalize`). A
/// pass is not issued while a rotation waits, so a pass that named one of
/// those keys was read no later than that epoch, and the buyer's side of a
/// purchase made under it with no node answering is still signed by that key
/// (`Member::signs_under_pass`). One is enough: a second rotation is asked for
/// no earlier than the first is finalized, at least `k::VETO_WINDOW_EPOCHS`
/// after the first was asked for, and so finalized past the window of every
/// purchase a pass read before the first could carry.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct LastRotation {
    pub opened_epoch: u64,
    pub retired: Vec<Key>,
}

/// Consented arbitration terms as a transaction carries them.
///
/// This is a WIRE type: `award_cap` is in major units and is an `f64`, like
/// every other amount a signed transaction carries, because the transaction is
/// the API edge and the wallet composes it. It is validated and converted
/// exactly once, at acceptance, into the stored [`ArbTerms`] beside it — which
/// is where the NaN and negative refusals live, since `to_minor` clamps both
/// to zero and a clamp is not a refusal.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct ArbTermsWire {
    pub arbiters: BTreeSet<MemberId>,
    pub quorum: u32,
    pub window_epochs: u64,
    /// Award ceiling, major units.
    pub award_cap: f64,
}

/// Consented arbitration terms as the ledger stores them, pinned at acceptance
/// and immutable after.
///
/// The same terms as [`ArbTermsWire`] with the ceiling in MINOR UNITS, so the
/// comparison against a median attestation is integer on both sides — and
/// the two parties and the amount the panel was consented FOR. A row's own
/// `debtor`, `creditor` and `original` move at substitution: the row becomes
/// the first seed member's claim, with the seed member as creditor and their
/// share as the amount. The panel does not move with them — it names the
/// buyer's remedy against the SELLER for non-delivery — so the parties it
/// binds are recorded here, on the terms, and the award is minted between
/// them and bounded by this amount whatever the row says now
/// (`apply::arb_award`). Recorded on the terms rather than on every contract
/// because only a row with a panel ever reads them.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ArbTerms {
    pub arbiters: BTreeSet<MemberId>,
    pub quorum: u32,
    pub window_epochs: u64,
    /// Award ceiling, minor units.
    pub award_cap: u64,
    /// The buyer at acceptance: who an award is owed TO.
    pub debtor: MemberId,
    /// The seller at acceptance: who an award is owed BY.
    pub creditor: MemberId,
    /// The obligation's original amount, minor units: the third bound on an
    /// award, beside the median and the ceiling.
    pub amount: u64,
}

/// **The stretch `(lo, hi]` of its buyer's count an offline purchase
/// claims**, in minor units: the part of the running total of cover the
/// buyer has promised offline that this purchase may draw, from where the
/// buyer's wallet stands as far as the part it expects covered. A purchase
/// draws no more cover than the stretch is long, and nothing of the capacity
/// the buyer's earlier offline promises, not yet ordered, may still need
/// (`sale::count`). An empty stretch (`lo == hi`) claims nothing: an IOU from
/// the start.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct Stretch {
    pub lo: u64,
    pub hi: u64,
}

impl Stretch {
    /// How much of the count the stretch claims.
    pub fn len(&self) -> u64 {
        self.hi.saturating_sub(self.lo)
    }

    /// Whether it claims nothing.
    pub fn is_empty(&self) -> bool {
        self.hi <= self.lo
    }
}

/// **What a purchase signed with no node answering carries**: the ledger
/// epoch of the pass its seller read, and the stretch of the buyer's count it
/// claims. The ledger verifies no pass; the epoch is the one figure of it the
/// ledger reads: it bounds the purchase's window (`k::MAX_TX_LIFETIME_EPOCHS`
/// past it), dates its cover window (`Params::cover_window_epochs`), and
/// admits a purchase whose buyer was suspended after the pass was read
/// (`sale::count`). A purchase made with a node answering carries none and
/// draws cover as any purchase does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct OfflineTerms {
    pub pass_epoch: u64,
    pub stretch: Stretch,
}

impl ArbTermsWire {
    /// Cross the boundary: the wire's ceiling, rounded the same way every
    /// other amount entering the ledger is, beside the parties and the amount
    /// the terms bind. Call only after `check_arb` has refused a ceiling that
    /// is not a finite non-negative number, and after the parties have ids.
    pub fn into_stored(self, award_cap: u64, debtor: MemberId, creditor: MemberId, amount: u64) -> ArbTerms {
        ArbTerms {
            arbiters: self.arbiters,
            quorum: self.quorum,
            window_epochs: self.window_epochs,
            award_cap,
            debtor,
            creditor,
            amount,
        }
    }
}

/// What remains of reputation once standing is a cut.
///
/// `open_default` is in MINOR UNITS. It is adjusted incrementally — up at a
/// default, down at a cure — and a running `f64` sum drifts from what a
/// recount says. See `Member.debt_out`.
///
/// Settled volume, per-creditor evidence, seed yield and their decayed
/// counters were all proxies for "how much does the community back this
/// account", and the stake graph answers that directly. What is left is the
/// part no cut can express: whether this account is currently in default, and
/// the advisory velocity counters the client shows.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Reputation {
    /// Outstanding defaulted amount, minor units (cured by late discharge).
    pub open_default: u64,
    /// Advisory debt-velocity counters for the current epoch, minor units: the
    /// debt this member took on and the debt it paid down. They sit in the
    /// hashed `Member` leaf, so they are integers like every amount in state
    /// (a running `f64` sum depends on the order its terms arrive in); the
    /// views serve them as `f64` (`d_in`, `d_out`), where the client scores a
    /// ratio of them. Reset at every epoch boundary rather than accumulated
    /// indefinitely, and re-denominated with the unit.
    pub d_in_minor: u64,
    pub d_out_minor: u64,
}

/// **What a member sold, by term**: a tally no transition reads, kept for the
/// views alone (`State::sold_minor`, `/member`'s `sold`), so a member can see
/// a term of its own sales beside what it stands behind, and members choosing
/// seed members can see whether anybody buys from one. A term is
/// `epoch / min_maturity_epochs`, the chain's term from epoch 0.
///
/// **Rotated by the sale that lands in a later term, never at a boundary**
/// (`State::count_sale`): a sale in the term after `term` moves `this` into
/// `before`, one further on clears both, so no boundary walks every member,
/// and the reader asks how far behind `term` the epoch stands.
///
/// **What counts is what the buyers paid the member for what it sold**, the
/// price less what only nets (`sale::sale`): what a buyer's negative debt
/// paid it, what the community covered and what the buyer owes it as an IOU,
/// the invitation's guarantee sale and a payment down included. A repayment
/// in kind (`sale::repays`) and the netting inside a larger purchase are the
/// seller paying its own IOUs, not the buyer paying it, and a remainder at
/// dust that books nothing is forgone; an arbitration award is a remedy, sold
/// by nobody, and takes nothing back from the sale it remedies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Sold {
    /// The term `this` counts.
    pub term: u64,
    /// Minor units sold in `term`.
    pub this: u64,
    /// Minor units sold in the term before `term`.
    pub before: u64,
}

/// What bought a row, and what it holds for as long as the row exists.
///
/// **A row is a stock, and its price is a reservation on the graph.** A write
/// budget bounds a RATE — it refills every epoch — while a row is permanent,
/// hashed into every state root and retired by nothing, so the two are priced
/// differently: the seat takes one seat unit of flow from the community's
/// seed to the SPONSOR, on the stake graph itself, on a reservation pair the
/// credit layer never reads, and it is never given back.
///
/// Shared and permanent, both, or the bound is not one. Per-account headroom
/// reads the same backing once per child, so a farm behind one edge of 500.00
/// compounds; a seat that shrank with decay would be renewed by an
/// accomplice's free trades at 0.5% of the backing an epoch. Held on the
/// shared graph and never released, `unit x seats(S)` cannot exceed the
/// all-time peak of the arcs into any superset of `S` that holds no
/// seed member: 50 rows behind one edge of 500.00, 500 behind 5,000.00.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Seat {
    /// The member whose reach paid for the row.
    pub sponsor: MemberId,
    /// Exactly which arcs the seat holds, and how much on each — the same
    /// shape an obligation's hold has, and released by exactly one line when
    /// the sweep retires the row for standing empty (`State::release_seat`).
    /// No transition releases it: a row that holds anything keeps its seat
    /// for as long as it holds it.
    pub held: flow::Held,
    /// The seller this seat was drawn for, where the sponsor is a buyer of
    /// that seller rather than a signer of the trade (`Due::Drawn`) — the
    /// other half of the sponsor's `Member::drawn` record, so the audit reads
    /// the pair from both sides.
    #[serde(default)]
    pub drawn_for: Option<MemberId>,
    /// **The member standing behind this row's first purchase**, where the
    /// row was seated as the SELLER of an ordinary purchase (`Stood`): the
    /// buyer that signed it, which a drawn seat's sponsor is not. `None` for
    /// a row seated as a buyer, whose purchase its seller stood behind
    /// (`sale::guarantee`), and once the window is spent or has passed.
    #[serde(default)]
    pub stood: Option<Stood>,
}

/// **A member stands behind a newcomer it bought from.** A sale that seats
/// its seller records, on the new row, that the buying member stands behind
/// the row's first purchase, from anybody, for one term, up to what it paid
/// for the seating: covered on the buyer's standing as an invitation is on
/// the inviter's (`sale::purchase`). Spent by the row's first purchase that
/// books a debt, guaranteed or not; cleared by the boundary once the term has
/// passed (`apply::sweep_cranks`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Stood {
    /// The buyer that signed the seating purchase.
    pub by: MemberId,
    /// The last epoch the first purchase is stood behind in: the seating's
    /// epoch plus the chain's term.
    pub until: u64,
    /// What the seating purchase was for, minor units: the most the
    /// guarantee stakes.
    pub up_to: u64,
}

/// **What the ledger records of a member's count**: the running total of
/// cover its offline purchases have claimed, in minor units, each purchase a
/// stretch of it (`Stretch`). Below `settled` every point is booked or past
/// its cover window, and nothing is kept of it; above it, each stretch an
/// offline purchase booked inside its cover window, disjoint, keyed by where
/// it starts, with the epoch of the pass it was signed under. What lies above
/// `settled` and is recorded by none is claimed by an offline promise not yet
/// ordered: the cover a later stretch of the member may not draw while that
/// promise may still be inside its window (`sale::count`).
///
/// A count is a tally of claims, not an amount anybody holds, so a
/// re-denomination leaves it as it stands.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Count {
    /// The settled floor: every point below it is booked or past its cover
    /// window.
    pub settled: u64,
    /// The stretches recorded above the floor, by where each starts.
    pub stretches: BTreeMap<u64, Recorded>,
}

/// A stretch the ledger recorded: where it ends, and the epoch of the pass it
/// was signed under, the latest of its pieces'. Pieces whose passes were read
/// in one checkpoint (`sale::count::CHECKPOINT_EPOCHS`) and that meet are kept
/// as one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Recorded {
    pub hi: u64,
    pub pass_epoch: u64,
}

impl Count {
    /// **The highest point of the count the ledger has recorded**: where an
    /// honest single device's next stretch starts when none of its own
    /// offline promises is still inside its cover window.
    pub fn top(&self) -> u64 {
        self.stretches
            .last_key_value()
            .map_or(self.settled, |(_, r)| r.hi.max(self.settled))
    }

    /// How much of `(lo, hi]` no recorded stretch covers.
    pub fn free(&self, lo: u64, hi: u64) -> u64 {
        if hi <= lo {
            return 0;
        }
        hi - lo - self.recorded_within(lo, hi)
    }

    /// Whether a recorded stretch claims a point of `(lo, hi]`.
    pub fn overlaps(&self, lo: u64, hi: u64) -> bool {
        hi > lo && self.stretches.range(..hi).next_back().is_some_and(|(_, r)| r.hi > lo)
    }

    /// **How much of `[floor, lo)` no recorded stretch covers**: what the
    /// member's offline promises below `lo`, not yet ordered, may still
    /// claim.
    pub fn held(&self, floor: u64, lo: u64) -> u64 {
        if lo <= floor {
            return 0;
        }
        lo - floor - self.recorded_within(floor, lo)
    }

    /// The length of the recorded stretches inside `(lo, hi]`.
    fn recorded_within(&self, lo: u64, hi: u64) -> u64 {
        self.stretches
            .range(..hi)
            .rev()
            .take_while(|(_, r)| r.hi > lo)
            .map(|(&a, r)| r.hi.min(hi) - a.max(lo))
            .fold(0u64, u64::saturating_add)
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Member {
    pub id: MemberId,
    pub keys: Vec<Key>,
    /// **The account's address, fixed when the row is seated**
    /// (`State::address_of` of this chain's id and the key it was seated
    /// with) and never changed: a guardian rotation keeps it, so a code or a
    /// contact naming it still reaches this account, and a re-founded ledger
    /// keeps the addresses it copies. Bound to the chain id, so the same key
    /// seated on another ledger, by its holder or by anybody who took it, is
    /// another account there. `None` for a corridor row, which holds no key.
    #[serde(default)]
    pub address: Option<[u8; 20]>,
    /// **The keys a guardian rotation took this account off**, in the order
    /// they were retired: each still claimed by this account on this ledger
    /// (`key_index` names it), so nobody can seat it again and take the
    /// account's address or be paid in its name, and none of them signs
    /// (`has_key` reads `keys` alone), but for the buyer's side of a purchase
    /// made with no node answering under a pass read no later than the epoch
    /// the rotation was asked for in (`signs_under_pass`). A row holding one is never retired
    /// (`apply::retire_empty_rows`), so a key once rotated away stays spoken
    /// for as long as the ledger runs.
    #[serde(default)]
    pub retired_keys: Vec<Key>,
    /// The key this member's VALIDATOR signs consensus with, if they run one.
    ///
    /// **It is not one of `keys`, and that is the whole of it.** A validator
    /// key lives unencrypted on a server that answers the internet; a member
    /// key signs `Sale` and `DeclareSeed`. They were the same
    /// key: seating a validator's consensus key as its member key makes a
    /// validator host compromise hand the attacker the operator's economic
    /// identity, and makes restoring that recovery phrase into the wallet turn
    /// a phone's vault into a hot consensus key.
    ///
    /// `None` for every member who runs no validator, which is nearly all of
    /// them. A member cannot be given voting power without one
    /// (`ET-VAL-004`), and `SetConsensusKey` is how an operator registers or
    /// rotates it — rotating the box without touching the account.
    #[serde(default)]
    pub consensus_key: Option<Key>,
    pub status: MemberStatus,
    pub joined_epoch: u64,
    pub guardian: Option<GuardianConfig>,
    pub pending_rotation: Option<PendingRotation>,
    /// **Support**: the members this one directs a share of its sales'
    /// proceeds to, each with its share as a fraction, the whole at most one.
    /// What a sale brings in goes first to the supporter's own obligations
    /// falling due within a third of the term (`Params::direct_after_own_epochs`),
    /// and each beneficiary
    /// then takes its share of the rest, paying down what it owes and never
    /// more: what it does not owe stays with the supporter (`sale::split`).
    ///
    /// The listing is the supporter's alone. Being paid cannot hurt anybody, so
    /// no beneficiary approves it, and nothing caps it by a stake. The cap at
    /// what the beneficiary owes bounds no beneficiary — a purchase from it
    /// still moves negative debt to it — but what a standing order does: it
    /// retires debt, and never parks the medium in an account nobody need spend.
    pub beneficiaries: BTreeMap<MemberId, f64>,
    /// Reverse index: members who list this member as a beneficiary.
    pub supporters_of: BTreeSet<MemberId>,
    pub rep: Reputation,
    /// **The positive balance**, minor units: what this member has been paid
    /// for what it sold and has not yet spent or used to pay down a debt.
    /// Spendable with any member. Never beside a debt: a receipt pays down
    /// what its receiver owes before anything is held (`sale::receive`), so a
    /// member with `pos > 0` owes nothing, which the audit asks.
    ///
    /// Its sum over the ledger is exactly what live rows owe the COMMUNITY
    /// (`Contract::community_part`): a unit of balance is the other face of a
    /// unit of covered debt, written together by a purchase and retired
    /// together by a receipt, a listing's run-down or the levy for legs.
    #[serde(default)]
    pub pos: u64,
    /// **The epoch stamped on each part of `pos`**, `(epoch, amount)`, the
    /// one stamped first first, summing to `pos`. A part is created by the
    /// covered purchase that made it, stamped `Params::fade_epochs` ahead, and
    /// keeps that stamp wherever it is spent. It keeps its value: a listing
    /// runs it down to nothing by its stamp (`sale::lapse`); past its stamp
    /// it is parked, and the levy for a default's legs lends from it, after
    /// the reserve and the seed members' balances and before every younger
    /// balance (`sale::levy_order`), each holder's parts stamped first first,
    /// and a covered debt falling due unpaid is carried by it (`sale::carry`).
    /// Stamped at creation, so a vote on `ParamKey::FadeTerms` reaches no part
    /// already held. The parts past their stamp are merged into one at every
    /// credit (`sale::credit`), so the list holds at most one part per epoch
    /// of the longest window and one more.
    #[serde(default)]
    pub pos_parts: Vec<(u64, u64)>,
    /// Cached total outstanding debt as debtor, MINOR UNITS (active + expired
    /// uncured).
    ///
    /// **A running sum in `f64` drifts from a recount, and the audit compares
    /// the two.** Every acceptance adds and every discharge subtracts, so the
    /// error accumulates with an account's traffic while the recomputed book
    /// is a fresh sum each time; at institutional volumes the difference
    /// crosses any tolerance the audit could pick, and then every honest node
    /// halts at the same height on a ledger where nothing went wrong. Integers
    /// remove the question rather than tightening the tolerance: the
    /// comparison in `invariants` is exact.
    pub debt_out: u64,
    /// Operation bonds encumbered and not yet released, minor units, keyed by
    /// the epoch at which they release. Reserved headroom, never a balance:
    /// nothing here is owed to anyone, and every entry returns to the member
    /// on schedule unless forfeited.
    pub bonds: BTreeMap<u64, u64>,
    /// Bonded transitions already spent from this epoch's free allowance.
    pub bond_free_used: u32,
    /// Consecutive epochs in which the gate denied this member and it never
    /// returned under its ceiling.
    pub bond_saturated_epochs: u64,
    /// Whether the gate denied this member during the open epoch.
    pub bond_denied_this_epoch: bool,
    /// What bought this row: the sponsor and the arcs their seat holds.
    /// `None` for a row a ceremony seated — genesis and `seed::enact` write
    /// their own seed members, and a ceremony is the door the seat prices.
    #[serde(default)]
    pub seat: Option<Seat>,
    /// One self-act the seat paid for, held until the row spends it on a
    /// transition about itself and nobody else — registering guardians is the
    /// one a newcomer wants — and spent by a refusal too. A stock, not a rate:
    /// bounded by seats, which are bounded by the seed, so N rows hold N and
    /// no more. `false` for a ceremony's own rows.
    #[serde(default)]
    pub seat_slot: bool,
    /// **The seats this member's reach carries for sellers it owes**: seller →
    /// the row the ledger seated on that seller's trade, drawn on this
    /// member's reach because nobody who signed it had any
    /// (`State::drawn_sponsor`). At most one live seat per seller, which is
    /// the whole of what a seller can take from one buyer; the row named is
    /// one whose `seat.sponsor` is this member, and the sweep that retires it
    /// removes the entry with the seat.
    #[serde(default)]
    pub drawn: BTreeMap<MemberId, MemberId>,
    /// **Each substitution leg this seed member owes, beside the subrogated
    /// piece it answers**: `(leg, piece)`, one pair per default it stepped
    /// into (`loss::substitute`), the leg closed as it is written where its
    /// negative debt paid the whole share at once.
    /// The two are one loss seen from either end — the piece's hold still
    /// sits on this member's seed arc, and the leg is its debt — and what the
    /// defaulter pays on the piece reaches this member and pays the leg. So
    /// new cover nets each pair ONCE (`State::seed_available`), the smaller
    /// of what the leg still owes and what the piece still holds on the arc.
    /// The leg is owed to the community for a term, and back to the levy as
    /// far as the levy has lent it, a slice a boundary over the term after
    /// (`Contract.lent`; `Owed::Levy` once lent whole); either way the pair
    /// stands while the leg owes or the piece holds, and the sweep drops it
    /// once neither does (`apply::drop_settled_legs`).
    #[serde(default)]
    pub legs: Vec<(ContractId, ContractId)>,
    /// **What this member's listing has run down into each beneficiary's
    /// debts to the community and not yet staked**, minor units, summed per
    /// beneficiary. The run-down is at the boundary, where nobody signs; the
    /// stakes it earns are written by the next transaction this member signs,
    /// each capped by what it may confer then (`sale::stake_relieved`), so a
    /// stake is only placed by a transition its payer signed. Emptied by that
    /// transaction; a listing is one, so every entry names a beneficiary the
    /// current listing holds, at most 64.
    #[serde(default)]
    pub relieved: BTreeMap<MemberId, u64>,
    /// **What the levy has taken from this member's negative debt and not yet
    /// given back**, minor units. Raised by every levy that reaches the
    /// member's parts (`sale::levy_legs`), lowered by every hand-back
    /// (`sale::hand_back`), which splits what seed members paid back on the
    /// legs the levy lent them in proportion to it. An exit forfeits it: an exited row holds no negative
    /// debt, so nothing is handed back to it.
    #[serde(default)]
    pub levied: u64,
    /// **The epoch of the last transition this member signed that applied**
    /// (`apply::apply_with_cache`, after dispatch, so a refused envelope
    /// stamps nothing; an `Assent` stamps before it weighs, since the assent
    /// is the signature). A seed member silent for
    /// `k::FRANCHISE_SILENCE_TERMS` terms past it votes with nothing
    /// (`State::live_seed_minor`). A ceremony's rows hold 0 until the block
    /// that brings a fresh chain to the wall clock stamps them with the epoch
    /// it reaches (`State::begin_block`), and 0 reads as signing now: a real
    /// chain's first blocks climb some 20,000 epochs, and silence counted from
    /// 0 would lapse every founder on its first day. The clock does not run
    /// while the member is suspended, and the enactment of its `Unsuspend`
    /// stamps it, so its window restarts at the reinstatement.
    #[serde(default)]
    pub last_signed_epoch: u64,
    /// **What this member sold in this term and the one before** (`Sold`): a
    /// tally for the views; no transition reads it.
    #[serde(default)]
    pub sold: Sold,
    /// **This row is a corridor to the named partner chain** (`State::corridors`),
    /// and the registry names the row back (`invariants::corridors_hold`). An
    /// ordinary member in every other respect, it holds no key, no seed, no
    /// guardian and no consensus key, so nobody signs for it and no transition
    /// that needs its signature can apply; the chain's own certificate is its
    /// authority.
    #[serde(default)]
    pub corridor: Option<String>,
    /// **What the ledger records of this member's count** (`Count`): the
    /// stretches its offline purchases claimed inside their cover windows,
    /// and the floor they settle under. Read and written by its own offline
    /// purchases only (`sale::count`).
    #[serde(default)]
    pub count: Count,
    /// **The epoch the community's vote suspended this member in**, while it
    /// is suspended (`apply::enact`). A purchase it signed with no node
    /// answering, under a pass read at or before this epoch, is booked as an
    /// IOU with no cover rather than refused. Cleared by the reinstatement
    /// and by an exit; `None` for a member suspended before the ledger kept
    /// it.
    #[serde(default)]
    pub suspended_at: Option<u64>,
    /// **The epoch this member's exit falls due at**, while one is pending:
    /// its first `Exit` asked to leave, and the second leaves no earlier than
    /// this (`apply::exit`), `sale::count::EXIT_DELAY_EPOCHS` past the epoch
    /// it asked in, so every purchase a pass read before the request can
    /// still carry reaches the ledger first. Cleared by the exit and by a
    /// `Stay`.
    #[serde(default)]
    pub exit_at: Option<u64>,
    /// **The epoch the ledger found this active row empty in**, while it
    /// stays so: holding nothing, owing nothing and named by nothing, past
    /// its retention window (`apply::retire_empty_rows`). No pass is issued
    /// to a row so marked, and the row is retired no earlier than
    /// `sale::count::EXIT_DELAY_EPOCHS` past this epoch, as an exit waits, so
    /// every purchase a pass read before it can still carry reaches the
    /// ledger first. Cleared at the first sweep that finds the row named or
    /// holding something again.
    #[serde(default)]
    pub empty_since: Option<u64>,
    /// **The last guardian rotation that moved this account's keys**
    /// (`LastRotation`), kept until the next one replaces it.
    #[serde(default)]
    pub last_rotation: Option<LastRotation>,
}

impl Member {
    /// Total encumbrance, minor units: the sum of unreleased bonds.
    pub fn bond_enc(&self) -> u64 {
        self.bonds.values().sum()
    }
    pub fn has_key(&self, k: &Key) -> bool {
        self.keys.iter().any(|x| x == k)
    }
    /// A key this account holds or held: one it signs with, or one a
    /// rotation retired, which still names it and signs nothing but what
    /// `signs_under_pass` takes.
    pub fn holds_key(&self, k: &Key) -> bool {
        self.has_key(k) || self.retired_keys.iter().any(|x| x == k)
    }
    /// **Whether `k` signs for this account as the buyer of a purchase made
    /// with no node answering under a pass read at `pass_epoch`**: a key it
    /// signs with, or one its last rotation retired when the pass was read no
    /// later than the epoch that rotation was asked for in (`LastRotation`).
    /// Such a pass named the key, and every purchase it carries reaches the
    /// ledger within `sale::count::OFFLINE_WINDOW_EPOCHS` of it. The buyer's
    /// side alone: a seller signs again with its new key.
    pub fn signs_under_pass(&self, k: &Key, pass_epoch: u64) -> bool {
        self.has_key(k)
            || self
                .last_rotation
                .as_ref()
                .is_some_and(|r| pass_epoch <= r.opened_epoch && r.retired.contains(k))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ContractStatus {
    Active,
    Settled,
    Expired,
    Cured,
}

/// **Whom a row is owed to**, which decides where a payment on it goes.
///
/// A purchase pays its seller at once, from the buyer's balance or by growing
/// the buyer's debt to the community as far as it covers, so the COVERED part of
/// what it books is owed to the community and not to the seller: any balance
/// the buyer later receives pays it down, whoever it came from. What the
/// community did not cover is the seller's own IOU on the buyer, paid
/// automatically from the buyer's later receipts. A row holds both, covered
/// first, which is the order a receipt pays them in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Owed {
    /// A purchase, or an award the community covered in part
    /// (`apply::arb_award`): `covered_part()` to the community, `uncovered` to the
    /// creditor.
    #[default]
    Purchase,
    /// The whole row to its creditor: an IOU, an award nothing covered, a
    /// seed member's subrogated claim, a creditor's remnant after a default,
    /// a piece of a covered purchase carried by a holder of parked negative debt
    /// (`Contract::carried`).
    Creditor,
    /// The whole row to the community: a seed member's share of a default it
    /// stepped in for (its leg), which nobody holds and any receipt pays down,
    /// owed for a term before the levy lends it, and through the term after,
    /// as the levy lends it a slice a boundary, owed to the community for what
    /// is not lent yet (`Contract.lent`). Closed as it is written where the
    /// seed member's negative debt paid the whole share (`loss::substitute`).
    Community,
    /// Nothing, ever: the record of a purchase paid from the buyer's balance,
    /// closed as it is written. It names who bought from whom and for how
    /// much, and carries a panel's window where the parties agreed one; it is
    /// no obligation, so nothing reads it as one — a seller's draw follows
    /// what a buyer OWES it (`State::draw_candidates`), never what it paid.
    Paid,
    /// The whole row back to the holders the levy took from: a seed member's
    /// leg that fell due unpaid and that the levy has lent it whole, a slice a
    /// boundary over the term after its date (`sale::levy_legs`,
    /// `Contract.lent`, equal to `outstanding` here).
    /// Still the seed member's own debt, in default, paired with its piece
    /// (`Member.legs`); nobody holds it, so it names its own debtor where a
    /// creditor would stand, holds nothing and is uncovered, as a leg does.
    /// What the seed member's receipts pay on it — its own sales, and its
    /// defaulter's payments on the piece, which pay the leg first — goes into
    /// the reserve (`State::recovered`), which hands it back at the next
    /// boundary in proportion to what each holder is owed (`Member.levied`,
    /// `sale::hand_back`).
    Levy,
}

/// What a reservation took for one obligation: a hold of its own, or a draw
/// on the pool (`State::reserve_capacity`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Taken {
    /// The arcs a seed member's own debt holds, fixed.
    Fixed(flow::Held),
    /// The amount a debtor who declares no seed draws on the pool, and the
    /// seed arcs the search that admitted it drew, by seed member
    /// (`Contract.sources`).
    Pooled(u64, Vec<(usize, u64)>),
}

impl Taken {
    /// Nothing held: what clears a row's hold.
    pub fn nothing() -> Taken {
        Taken::Pooled(0, Vec::new())
    }

    /// Minor units the obligation now holds.
    pub fn amount(&self) -> u64 {
        match self {
            Taken::Fixed(h) => h.amount(),
            Taken::Pooled(a, _) => *a,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Contract {
    pub id: ContractId,
    pub debtor: MemberId,
    pub creditor: MemberId,
    /// What is still owed, MINOR UNITS. Integer for the same reason
    /// `Member.debt_out` is — it is decremented by every partial discharge —
    /// and for one more: a covered obligation owes exactly what it HOLDS, and
    /// the hold is integer, so the audit's clause is an equality rather than a
    /// comparison against a tolerance.
    pub outstanding: u64,
    /// What it was booked at, minor units.
    pub original: u64,
    pub maturity_epoch: u64,
    pub status: ContractStatus,
    pub created_epoch: u64,
    /// The epoch the claim was ACCEPTED, which a subrogated piece inherits
    /// where `created_epoch` restarts: the base the cover horizon is measured
    /// from. `created_epoch` stays the row's own — the arbitration window and
    /// the retention sweep read it.
    pub accepted_epoch: u64,
    /// Whom the row is owed to (`Owed`).
    #[serde(default)]
    pub owed: Owed,
    /// Whether this obligation reserved flow at acceptance.
    ///
    /// Capacity bounds what the community COVERS, not what a member may
    /// choose to risk. A covered obligation holds a reservation and the
    /// recourse machinery stands behind it; an uncovered one reserves nothing,
    /// triggers no community recourse, and the creditor bears it alone.
    pub covered: bool,
    /// **The part of `outstanding` at the creditor's own risk**, minor units.
    ///
    /// A claim is covered up to what the debtor's capacity carried when it was
    /// accepted and uncovered above it: a request one unit over capacity is
    /// not wholly the creditor's, only that unit is. So every live row holds
    /// exactly `outstanding − uncovered` — the equality the audit compares, in
    /// integers — and `covered` is that being positive. A payment comes off the
    /// COVERED part first and this part LAST ([`Contract::pay_down`]): the
    /// seed is the fallback for a debtor who does not pay, so a debtor who
    /// does releases it first, and what a default costs the creditor is
    /// exactly what they lent past capacity. Every transition that drops a
    /// claim's cover sets it to `outstanding`; a closed row owes nothing and
    /// carries zero.
    pub uncovered: u64,
    /// Exactly what this obligation holds: which stake edges, which seed
    /// arcs, how much on each. Empty for an uncovered obligation.
    ///
    /// Stored on the contract rather than recomputed, because settlement must
    /// be the exact INVERSE of acceptance. Releasing proportionally across the
    /// arcs incident to the debtor is not the inverse of anything: it strands
    /// the upstream half of every multi-hop path, so settling an obligation
    /// destroys capacity nothing was behind. Holding the augmentation itself
    /// also closes the old release-ORDER question by construction — there is
    /// no order to choose when the answer is "precisely what was taken".
    ///
    /// A default deliberately does NOT release it (`mark_expired`): the flow a
    /// defaulter committed stays committed, which is why stealing through a
    /// default costs the thief exactly what they hold and cannot be repeated.
    pub held: flow::Held,
    /// **What this obligation draws on the POOL**, minor units — zero for
    /// every hold above, which is then empty.
    ///
    /// A live covered obligation of a debtor who declares no seed holds no
    /// arcs of its own: the ledger's pool (`State::pool_reserved`) is one flow
    /// delivering to each such debtor the sum of this field over its claims,
    /// and a later request may rearrange the pool without touching this row
    /// (`flow::reserve_pooled`). The arcs become this claim's own only when
    /// its loss has to be pinned: a default takes this much of the pool into
    /// `held` (`State::pin`), and so does a debtor becoming a seed member.
    /// Which seed members absorb a default is therefore decided when the
    /// sweep marks it, from the pool as it stands that day.
    #[serde(default)]
    pub pooled: u64,
    /// **The seed arcs the search that admitted this pooled claim drew**, by
    /// seed member, minor units, summing to `pooled`: what the booking's
    /// reservation added to each seed arc (`flow::Shift::seed`), scaled down
    /// as the claim is paid and by a re-denomination, and empty on every row
    /// that draws nothing on the pool.
    ///
    /// **Who absorbs a default is decided at the booking, not by the pool's
    /// arrangement on the day of the sweep.** The pool names no claim, and a
    /// later request may reroute it (`flow::reserve_pooled`), so pinned off
    /// the pool as it stood, a seed member with an accomplice moved its
    /// defaulter's loss onto a peer at no net cost: the accomplice borrowed
    /// through a reversal that put the defaulter's draw on the peer's arc, and
    /// repaid. The pin takes the claim's routes from these first and re-takes
    /// the hold from them on the residual its withdrawal leaves, and any
    /// other seed arc stands behind only what they no longer reach
    /// (`State::pin`).
    #[serde(default)]
    pub sources: Vec<(usize, u64)>,
    /// **The member that invited the debtor and stands behind this, its first
    /// purchase** (`sale::guarantee`): the seller that seated it. The row is
    /// covered as far as the inviter's stake on the newcomer carries, and a
    /// default on it substitutes the inviter and not the seed members whose
    /// arcs it holds (`loss::substitute`): the inviter holds the piece and
    /// owes the leg, so the responsibility stays between the two who signed.
    /// Cleared where the loss lands, where the cover is paid or dropped, and
    /// where the row closes, so it names a member only on a live covered
    /// purchase (`invariants`); `None` on every other row.
    #[serde(default)]
    pub guarantor: Option<MemberId>,
    /// Consented arbitration (None = channel structurally closed).
    pub arb: Option<ArbTerms>,
    /// Panel attestations collected so far (arbiter -> attested amount).
    /// Minor units, so the median the award is taken from is exact.
    pub arb_attestations: BTreeMap<MemberId, u64>,
    /// The award has been minted (once-only).
    pub arb_awarded: bool,
    /// **What the panel awarded**, minor units: zero until the window closes,
    /// and zero if the quorum was not reached. The award is paid from the
    /// seller's balance first and owed as an IOU for the rest, so the part
    /// paid leaves no row of its own — this is the one place the ledger says
    /// what the panel decided, for the two parties to read.
    #[serde(default)]
    pub arb_award: u64,
    /// **What of a leg the levy has lent**, minor units, at most
    /// `outstanding`: zero on every row but a seed member's leg past its date.
    /// A leg that falls due unpaid is lent a slice at each boundary of the
    /// term after its date (`sale::levy_legs`), so for that term it is owed
    /// partly to the community (`outstanding − lent`) and partly back to the
    /// holders the levy took from (`lent`); once all of it is lent it is
    /// `Owed::Levy`. A receipt of the seed member's pays the lent part first,
    /// into the reserve (`State::recovered`) for the hand-back, and then the
    /// rest to the community. Scaled by a re-denomination with the row, never above it.
    #[serde(default)]
    pub lent: u64,
    /// **The corridor send this row is the record of**, where the purchase
    /// was one (`SendRecord`): the crossing's number, beneficiary, amount,
    /// day, route and how it ended. `None` on every other row.
    #[serde(default)]
    pub send: Option<SendRecord>,
}

impl Contract {
    /// What the seed stands behind: `outstanding − uncovered`, which is
    /// exactly what a live row holds.
    pub fn covered_part(&self) -> u64 {
        self.outstanding.saturating_sub(self.uncovered)
    }

    /// What is owed to the COMMUNITY: the covered part of a purchase, what
    /// of a leg the levy has not lent, nothing of a row owed to its creditor
    /// or back to the levy.
    pub fn community_part(&self) -> u64 {
        match self.owed {
            Owed::Purchase => self.covered_part(),
            Owed::Creditor | Owed::Paid | Owed::Levy => 0,
            Owed::Community => self.outstanding.saturating_sub(self.lent),
        }
    }

    /// What is owed to the creditor: the rest. For a leg, what the levy lent,
    /// owed back to the holders it took from.
    pub fn creditor_part(&self) -> u64 {
        self.outstanding - self.community_part()
    }

    /// Reduce what is owed by `paid`, the covered part first: the creditor's
    /// own part is what is left once the cover is repaid. The caller follows
    /// the hold down (`apply::rehold`).
    pub fn pay_down(&mut self, paid: u64) {
        self.outstanding -= paid.min(self.outstanding);
        self.uncovered = self.uncovered.min(self.outstanding);
        self.lent = self.lent.min(self.outstanding);
    }

    /// Reduce what is owed to the CREDITOR by `paid`, leaving the community's
    /// part where it is: what a netting pays, since the creditor is paid in
    /// kind. For a purchase that is the uncovered part; for a row owed wholly
    /// to its creditor it is the row, cover and all, and the hold follows it
    /// down (`apply::rehold`).
    pub fn pay_creditor(&mut self, paid: u64) {
        let paid = paid.min(self.creditor_part());
        self.outstanding -= paid;
        self.uncovered -= paid.min(self.uncovered);
        // A leg's creditor part is what the levy lent: paid back, it is lent
        // no more.
        self.lent -= paid.min(self.lent);
    }

    /// The claim loses the seed's cover, keeping every unit it owes, and the
    /// guarantee that stood behind the cover with it.
    pub fn drop_cover(&mut self) {
        self.hold(Taken::nothing());
        self.covered = false;
        self.uncovered = self.outstanding;
        self.guarantor = None;
    }

    /// Store what a reservation took, replacing whatever the row held.
    /// `Taken::nothing()` clears it.
    pub fn hold(&mut self, taken: Taken) {
        match taken {
            Taken::Fixed(h) => {
                self.held = h;
                self.pooled = 0;
                self.sources = Vec::new();
            }
            Taken::Pooled(a, sources) => {
                self.held = Default::default();
                self.pooled = a;
                self.sources = if a > 0 { sources } else { Vec::new() };
            }
        }
    }

    /// Minor units this row holds, fixed or pooled.
    pub fn holds(&self) -> u64 {
        self.held.amount() + self.pooled
    }

    /// **A carried row** (`sale::carry`): a piece of a covered purchase that
    /// fell due unpaid, which negative debt parked past its stamp paid the
    /// community for, owed whole to that holder for one more term, with its
    /// slice of the hold and the purchase's guarantee. Active, covered and owed
    /// to its creditor: no other row is all three (a subrogated piece is in
    /// default, and an IOU or an award nothing covered holds nothing).
    pub fn carried(&self) -> bool {
        self.status == ContractStatus::Active && self.covered && self.owed == Owed::Creditor
    }
}

// **A row records nobody's support, and must not.** A field saying whose
// directed proceeds paid it down would be written by `sale::split`, rescaled at
// every re-denomination and carried into the state root on every row — and
// read by nothing, because support couples PRODUCTION (a supporter's sale pays
// somebody else's debts) and never failure, as §Stability says. **Ledger state
// carries what must be ENFORCED.**

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum ProposalKind {
    ParamChange {
        key: ParamKey,
        value: f64,
    },
    Redenominate {
        num: u64,
        den: u64,
    },
    Suspend {
        member: MemberId,
    },
    Unsuspend {
        member: MemberId,
    },
    /// Validator voting power (0 removes the validator).
    ValidatorPower {
        member: MemberId,
        power: u64,
    },
    /// Seed amendment (§Governance): the AUTHOR declares an external commitment of
    /// `amount`, and the community endorses it.
    ///
    /// **It names no beneficiary, and that is the whole of its
    /// authorization.** A seed is a signed, standing consent to inherit the
    /// debts of those the community's stakes reach through you (§Recourse), so an
    /// amendment naming somebody else would volunteer a member as a seed member —
    /// the one thing no discharge in this alphabet does. The beneficiary is
    /// the proposal's author, by construction rather than by a check, so the
    /// consent is the author's own signature on the `Propose` and cannot be
    /// forgotten, spoofed, or refactored away.
    ///
    /// The amount is transition payload rather than a governed constant: what
    /// governance settles is the RATE (`ParamKey::SeedRate`), not the size of
    /// any one commitment.
    SeedAmendment {
        amount: f64,
    },
    /// Open a corridor to another chain: seat its row and record the partner's
    /// validator set and its unit (`v_base` in its own minor units) as read at
    /// `partner_height`, the rate one to one. Two thirds of the live roll.
    OpenCorridor {
        partner_chain_id: String,
        partner_set: Vec<(Key, u64)>,
        partner_height: u64,
        partner_unit: u64,
        /// Whether this community forwards onward to the partner from the
        /// opening (`Corridor.forwarding`), so a hub opens each corridor with
        /// the dial in one vote.
        forwarding: bool,
    },
    /// Close a corridor: every send still in flight is marked lost, the row's
    /// negative debt is swept to the reserve, every live debt the row owes
    /// falls due at once, and the row exits once it owes nothing and holds no
    /// bond; a row that owes stays, and its debts default at the next boundary
    /// onto the seed members that backed it. Refused only while the row holds
    /// a bond. Two thirds of the live roll.
    CloseCorridor {
        partner_chain_id: String,
    },
    /// Move a corridor to the chain that recovered its partner, keeping its row,
    /// its sends and its watermarks, and read the new set and unit; naming the
    /// chain id it already has re-anchors the recorded set, unit and height
    /// under that id. A unit that moved divides the rate as a
    /// `CorridorPartnerUnit` would. Two thirds of the live roll.
    RepointCorridor {
        partner_chain_id: String,
        new_chain_id: String,
        partner_set: Vec<(Key, u64)>,
        partner_height: u64,
        partner_unit: u64,
        /// The dial as the vote leaves it (`Corridor.forwarding`).
        forwarding: bool,
    },
    /// **The rate a corridor's mirrors pay at** (`Corridor.rate_ppb`): this
    /// ledger's minor units per one of the partner's, times 10^9. A dial like
    /// the horizon's, at the ordinary bar: within `k::DIAL_STEP_FACTOR` of the
    /// rate in force at the proposal and at the enacting assent, in
    /// `[1, corridor::MAX_RATE_PPB]`, once per corridor a
    /// `Params::gov_cooldown_epochs`, on an open corridor.
    CorridorRate {
        partner_chain_id: String,
        rate_ppb: u64,
    },
    /// **Whether this community forwards onward to a partner**
    /// (`Corridor.forwarding`): a reversible switch at the ordinary bar, no
    /// cooldown, on an open corridor. On, a send another partner's member
    /// routes on through this corridor is carried by the inbound row's
    /// standing (`corridor::forward`); off, it is refused after its wait.
    /// Appended after `CorridorRate`, so no earlier kind moves in the
    /// consensus encoding.
    CorridorForwards {
        partner_chain_id: String,
        forwarding: bool,
    },
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Proposal {
    pub id: ProposalId,
    pub kind: ProposalKind,
    pub author: MemberId,
    pub assents: BTreeSet<MemberId>,
    pub enacted: bool,
    /// The epoch this proposal was written in, so the sweep can retire it.
    /// Without it a proposal is a permanent row bought with one bond, and
    /// `Propose` is priced as a rate.
    pub opened_epoch: u64,
    /// **The epoch its wait started**, while the live roll carries it only
    /// because seed members silent for `k::FRANCHISE_SILENCE_TERMS` terms are
    /// out of it (`apply::standing`): it takes effect at the first boundary
    /// `k::LEVY_FRANCHISE_TERMS` terms on if the live roll still carries it
    /// then (`apply::wait_on_silence`), and the wait is cleared at the first
    /// boundary it does not while it is open. On an enacted proposal it stays
    /// as the record that the act waited, the only trace of an enactment at a
    /// boundary, which no transaction carries, and the retention is counted
    /// from its end (`apply::prune_closed_rows`). `None` on a proposal that
    /// waits, or waited, for nothing. The term is genesis data, so the day a
    /// wait ends is fixed when it starts.
    #[serde(default)]
    pub waits_from: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum ParamKey {
    RiskK,
    /// Charter visibility policy: 1.0 seals precise amounts to parties +
    /// validators (others see pow2 buckets); 0.0 = member-visible precise.
    /// Enacted at two thirds (`apply::adoption_threshold`): an amount once
    /// unsealed has been seen, and no vote sealing it again unsees it.
    SealAmounts,
    /// Operation-bond unit as a fraction of `v_base`. Its safe range is
    /// bounded ABOVE as strictly as below: a bond set too high is censorship
    /// by arithmetic — every rule still reads as neutral while ordinary
    /// members are priced out of writing. It prices writes and nothing else:
    /// a seat is priced by `SeatFraction`. Moved within `k::DIAL_STEP_FACTOR`
    /// of the value in force an enactment.
    BondFraction,
    /// Per-epoch stake decay numerator, over `DECAY_DEN`. Standing should
    /// reflect present backing rather than history.
    StakeDecay,
    /// Seed-amendment rate β (§Governance): what fraction of the tracked external
    /// seed one epoch of amendments may add. Bounded away from zero as well as
    /// from above — see `Params::safe_range`.
    SeedRate,
    /// The cover horizon, in epochs from a claim's ACCEPTANCE: a claim
    /// maturing past it is booked or left uncovered (`k::COVER_HORIZON_EPOCHS`).
    /// Read at acceptance and at extension, never by an invariant — a stored claim compared against a live dial is a halt
    /// waiting for the dial. Moved within `k::DIAL_STEP_FACTOR` of the value
    /// in force an enactment, and never inside the chain's term.
    CoverHorizon,
    /// How many terms ahead a part of negative debt is stamped
    /// (`k::FADE_TERMS`): the window a listing runs it down over. Read when a
    /// part is created and stamped on it (`Member.pos_parts`), so it moves
    /// new negative debt only. Moved at most `k::FADE_TERMS_STEP` an
    /// enactment.
    FadeTerms,
    /// The seat unit as a fraction of `v_base` (`k::SEAT_UNIT_FRACTION`):
    /// what one row holds of its sponsor's reach on the seat layer, so a seed
    /// carries `Σ seed / unit` rows. Apart from `BondFraction`, which prices
    /// writes: a vote on one moves nothing the other prices. Moved within
    /// `k::DIAL_STEP_FACTOR` of the value in force an enactment.
    SeatFraction,
    /// The fraction φ of a payer's conferrable one stake may carry
    /// (`k::STAKE_FRACTION`): what a seed reaches through any one payee is at
    /// most φ of it. Read at every stake write, so it moves stakes written
    /// after it and none standing. Moved within `k::DIAL_STEP_FACTOR` of the
    /// value in force an enactment.
    StakeFraction,
    /// The pass life, in epochs (`k::PASS_LIFE_EPOCHS`): how long past its
    /// reading a pass the validators sign stays good for an offline seller.
    /// Read by no transition: a validator writes it into the pass it signs,
    /// so it moves freely within its range. Appended, so no earlier key moves
    /// in the consensus encoding.
    PassLife,
    /// The cover window, in epochs (`k::COVER_WINDOW_EPOCHS`): how long past
    /// the epoch its pass was read an offline purchase still draws cover in
    /// the order of its buyer's count and holds back what it claims
    /// (`sale::count`). Moved within `k::DIAL_STEP_FACTOR` of the value in
    /// force an enactment. Appended, so no earlier key moves in the consensus
    /// encoding.
    CoverWindow,
}

// ------------------------------------------------------------- corridors --

/// **A corridor to a partner chain**: one row on this ledger (`row`), the
/// partner's validator set as the opening vote read it, and the two numbered
/// sequences that cross it, one in each direction: ours numbered as they are
/// made and carried on their contract rows (`Contract.send`), the partner's
/// handled once each inside a window of `k::CORRIDOR_WINDOW` numbers from the
/// watermark. **One leaf of the state root** (`root::Section::Corridors`,
/// keyed by `row`), re-hashed only when this corridor moves, and bounded:
/// the set, a window of records ahead of the watermark, the sends in flight
/// and the runs below the watermark.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Corridor {
    pub row: MemberId,
    pub status: CorridorStatus,
    /// The partner's consensus keys with their power, sorted by key, no key
    /// twice, total power above zero: whose signatures count as evidence about
    /// the partner (`corridor::verify_evidence`). Written by the opening vote
    /// and advanced by `CorridorSetUpdate`, so verifying evidence is a pure
    /// rule every replica computes alike and nothing foreign enters the cut.
    pub partner_set: Vec<(Key, u64)>,
    /// The partner height the recorded set was read at; a set update must read
    /// a later one.
    pub partner_height: u64,
    /// **The epoch the recorded set was recorded or last read again**
    /// (`State::epoch`): written by the opening, a repointing and every
    /// accepted set update, the same set read again at a higher partner height
    /// among them. The set is trusted `k::CORRIDOR_TRUST_EPOCHS` epochs from
    /// it and no longer (`corridor::trust_lapsed`, `ET-COR-017`).
    pub recorded_epoch: u64,
    /// **What a mirror pays here per minor unit the partner sent, times 10^9**
    /// (`corridor::RATE_ONE_PPB` is one to one): the opening writes one to
    /// one, a `CorridorRate` vote moves it a step at a time, a
    /// `CorridorPartnerUnit` divides it by the factor the partner
    /// re-denominated by and this ledger's own re-denomination multiplies it
    /// by its factor (`State::rescale`), so the rate is unchanged in real
    /// terms by either side's change of unit. At least one.
    pub rate_ppb: u64,
    /// **The partner's unit as recorded**: its `v_base` in its own minor units,
    /// read at `unit_height`. What a `CorridorPartnerUnit` compares the
    /// partner's served unit with. At least one.
    pub partner_unit: u64,
    /// The partner height `partner_unit` was read at; a unit update must read
    /// a later one.
    pub unit_height: u64,
    /// The first epoch a `CorridorRate` vote may enact again: one enactment a
    /// `Params::gov_cooldown_epochs` per corridor, as a parameter's.
    pub rate_cooldown_until: u64,
    /// **The dial: this community forwards onward to this partner**, for any
    /// partner's members (`corridor::forward`). Written by the opening or
    /// repointing vote, flipped by `ProposalKind::CorridorForwards` at the
    /// ordinary bar. Off, a send routed on through this corridor is refused
    /// after its wait (`ET-COR-015`).
    pub forwarding: bool,
    /// The number the next send on this ledger takes, from zero.
    pub next_send: u64,
    /// **Our sends in flight**, by number: the contract row each was booked
    /// on (`Contract.send`, the record), until it is settled or lost
    /// (`corridor::settle`, `sweep_lost`, `enact_close`), when it leaves
    /// this index and the record on its row says how it ended. What the
    /// page toward the partner reads (`views::corridor_sends_page_on`); a
    /// number below `next_send` not here is served `lost`.
    pub in_flight: std::collections::BTreeMap<u64, ContractId>,
    /// **The sends in flight by their sender**, the same numbers as
    /// `in_flight`, so the cap on stale sends (`k::MAX_STALE_SENDS`,
    /// `k::MAX_STALE_FORWARDS` for a corridor row) reads the sender's own
    /// and never the line.
    pub waiting: std::collections::BTreeMap<MemberId, std::collections::BTreeSet<u64>>,
    /// **The smallest of the partner's numbers this ledger has not handled**:
    /// every number below it is mirrored (`mirrored`), forwarded
    /// (`forwards`, until its outcome folds) or refused (no record). The
    /// numbers it may handle next are the WINDOW, `[next_mirror,
    /// next_mirror + k::CORRIDOR_WINDOW)`, in any order, each once; the
    /// watermark moves past the prefix handled whole (`corridor::advance`).
    pub next_mirror: u64,
    /// **The numbers ahead of the watermark refused here**: the window's
    /// bitmap, every entry in `(next_mirror, next_mirror + k::CORRIDOR_WINDOW)`.
    /// A refused number is dropped the moment the watermark passes it, since
    /// a number below the watermark with no record reads as refused, and a
    /// refused send costs the partner's members nothing, so no record of one
    /// outlives its place in the window.
    pub refused: std::collections::BTreeSet<u64>,
    /// **The calendar day the numbers from each run entered the window**
    /// (`State::calendar_epoch`), `(first number, day)`, sorted by number,
    /// days never decreasing: the opening writes `(0, day)`, and a watermark
    /// that moves from `a` to `b` on day `d` writes `(a + W, d)`, the numbers
    /// `[a + W, b + W)` having entered that day, unless the last run is of
    /// that day. A refusal's wait counts from the later of the send's day and
    /// the day its number entered the window (`corridor::entered_day`), so a
    /// send that waited outside the window behind a flood has a window of its
    /// own. Runs no number of the window reads are dropped; what remains is at
    /// most one run a day the watermark moved, never more than the window.
    pub entered: Vec<(u64, u64)>,
    /// **The partner's sends this ledger MIRRORED, ahead of the watermark**:
    /// at most a window of records, each kept whatever its age until the
    /// watermark passes it (or a number behind a stuck prefix could be
    /// mirrored twice), when it folds into `mirrored`.
    pub handled: std::collections::BTreeMap<u64, Handled>,
    /// **The partner's numbers below the watermark this ledger mirrored, as
    /// RUNS** `(first, last, epoch)`, sorted and disjoint, split only by the
    /// numbers refused (which hold no record: a number below the watermark
    /// in no run reads as refused), each stamped with the epoch of the newest
    /// mirror it holds and dropped two retentions after it
    /// (`corridor::prune`): longer than the partner keeps a send in flight
    /// before it is lost there (`corridor::sweep_lost`), so the record
    /// outlives every settlement the partner can still make. O(refusals) a
    /// corridor and never O(mirrors).
    pub mirrored: Vec<(u64, u64, u64)>,
    /// **The partner's sends this ledger FORWARDED** on another corridor,
    /// pending that onward send's word (`Forward`), by the partner's number,
    /// ahead of the watermark or below it (a forward is handled at once and
    /// holds no window place). Its outcome folds into `handled` or `refused`
    /// ahead of the watermark, into `mirrored` or a gap below it
    /// (`corridor::resolve_forward`).
    pub forwards: std::collections::BTreeMap<u64, Forward>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CorridorStatus {
    Open,
    Closed,
}

/// **The record of one payment out of this ledger across a corridor**, on
/// the contract row the send was booked on (`Contract.send`): the purchase
/// from the corridor row that paid it is the row, and this is what the row
/// says about the crossing. The sender is the row's debtor, the amount what
/// the partner is asked to pay in this ledger's minor units (`amount_minor`,
/// rescaled with the unit, since the row's own figure is only the part the
/// purchase booked). Kept as the row is kept.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SendRecord {
    /// The corridor row of this ledger the send crossed by (`Corridor.row`).
    pub row: MemberId,
    /// Its number in this ledger's order on that corridor.
    pub n: u64,
    /// The key to be paid, on the route's last chain or the partner's ledger.
    pub beneficiary: Key,
    pub amount_minor: u64,
    /// The calendar day of the send (`State::calendar_epoch`), the partner's
    /// wait counts from.
    pub day: u64,
    pub status: SendStatus,
    /// **The chains the payment goes on to past the partner**, in order,
    /// empty for a payment to the partner's own member: each a hub that
    /// forwards it on its corridor to the next (`corridor::forward`), the
    /// last the chain `beneficiary` is paid on. At most `k::MAX_ROUTE_HOPS`,
    /// all distinct, none this chain or the partner (`corridor::route_holds`).
    pub route: Vec<String>,
    /// **Where this send is a hub's forward**: the row of the corridor the
    /// payment came in by and the partner's number of it there, whose
    /// pending `Forward` this send's settlement resolves.
    pub forwarded_from: Option<(MemberId, u64)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SendStatus {
    /// In flight: the partner has not said how it handled it.
    Sent,
    Mirrored,
    /// The partner refused it. A refusal and its refund are one transition
    /// (`CorridorSettle`), so a send moves from `Sent` to `Refunded` and is
    /// never stored as `Refused`; the status is the vocabulary the served body
    /// shares with the partner's.
    Refused,
    Refunded,
    /// In flight when the corridor closed, or still in flight a
    /// `k::CLOSED_RETENTION_EPOCHS` of calendar days after the send
    /// (`corridor::sweep_lost`): the partner's word on it is no longer taken,
    /// and nothing is refunded. At a close the row's negative debt goes to the
    /// reserve (`corridor::enact_close`); swept on an open corridor the row
    /// keeps what it was paid, so the loss falls on the sender and never on
    /// the partner. A hub's forward lost reads refused to the partner it came
    /// from: its sender, the inbound row, bore it.
    Lost,
}

/// One of the partner's sends this ledger mirrored, ahead of the watermark:
/// the epoch it did, which the run it folds into is stamped with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Handled {
    pub epoch: u64,
}

/// One of the partner's sends this ledger forwarded on another corridor
/// (`Corridor.forwards`): that corridor's row and the number the onward send
/// took there, whose settlement says how the forward ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Forward {
    pub row: MemberId,
    pub m: u64,
}

/// **An answer a partner's validators attested**, as a transition carries it:
/// the path asked, the body served, the nonce the reader chose and each
/// attesting validator's key, the partner height IT answered at and its
/// signature over the attestation message for that height
/// (`attest::attest_digest`). **Attestations at different heights pool**: the
/// body is one byte string for all of them, and a state no older than the
/// smallest height held it, so that height (`corridor::verify_evidence_at`'s
/// `height_min`) is the one every rule reads. Whether it counts is
/// `corridor::verify_evidence`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct Evidence {
    pub path: String,
    pub body: Vec<u8>,
    pub nonce: [u8; 16],
    #[serde(with = "attestation_list")]
    pub attestations: Vec<Attestation>,
}

/// One validator's attestation of an answer: its consensus key, the partner
/// height its node answered at, and its signature over the attestation
/// message for that height.
pub type Attestation = (Key, u64, [u8; 64]);

/// **A 64-byte array on the wire**, which is more than serde's array impls
/// reach (they stop at 32): written as the tuple of 64 bytes serde writes for a
/// shorter array, so in the consensus encoding the 64 bytes with no prefix and
/// in JSON a list of 64 numbers. A signature, or a proof (`Tx::SetConsensusKey`),
/// names it with `#[serde(with = "crate::types::sig64")]`.
pub(crate) mod sig64 {
    use serde::de::{SeqAccess, Visitor};
    use serde::ser::SerializeTuple;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub(crate) struct Sig<'a>(pub(crate) &'a [u8; 64]);

    impl Serialize for Sig<'_> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            let mut t = s.serialize_tuple(64)?;
            for b in self.0 {
                t.serialize_element(b)?;
            }
            t.end()
        }
    }

    pub(crate) struct Owned(pub(crate) [u8; 64]);

    impl<'de> Deserialize<'de> for Owned {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> Visitor<'de> for V {
                type Value = Owned;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    write!(f, "a signature of 64 bytes")
                }
                fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Owned, A::Error> {
                    let mut out = [0u8; 64];
                    for (i, slot) in out.iter_mut().enumerate() {
                        *slot = seq.next_element()?.ok_or_else(|| serde::de::Error::invalid_length(i, &self))?;
                    }
                    Ok(Owned(out))
                }
            }
            d.deserialize_tuple(64, V)
        }
    }

    pub fn serialize<S: Serializer>(bytes: &[u8; 64], s: S) -> Result<S::Ok, S::Error> {
        Sig(bytes).serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 64], D::Error> {
        Ok(Owned::deserialize(d)?.0)
    }
}

/// The list of attestations is written by hand, each a triple of the key, the
/// height and the signature (`sig64`): in the consensus encoding the key's 32
/// bytes, the height's eight and the 64 bytes with no prefix, in JSON `[key,
/// height, signature]` with the key and the signature lists of numbers.
mod attestation_list {
    use super::sig64::{Owned, Sig};
    use super::{Attestation, Key};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(list: &[Attestation], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(list.iter().map(|(k, height, sig)| (k, height, Sig(sig))))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Attestation>, D::Error> {
        let list: Vec<(Key, u64, Owned)> = Vec::deserialize(d)?;
        Ok(list.into_iter().map(|(k, height, Owned(sig))| (k, height, sig)).collect())
    }
}
