//! Genesis values of the protocol constants.
//!
//! Governed constants live in the ledger's `Params` state; these are their
//! genesis values and the fixed (non-governed) algorithm parameters.

/// Reference denomination V_base.
pub const BASE_CAPACITY: f64 = 1000.0;
/// Dust threshold.
pub const DUST: f64 = 0.01;

/// Minor units per denomination unit — the scale at which the capacity path
/// works in integers.
///
/// Everything outside that path is `f64`, and this is the conversion at the
/// boundary. Two decimal places: the smallest unit a member can be asked to
/// think about, and small enough that rounding a stake down loses nothing that
/// matters against a credit limit.
pub const MINOR: f64 = 100.0;

/// The largest amount the ledger will book, in MINOR units.
///
/// **A clamp is not a refusal, and `to_minor` clamps at both ends.** It floors
/// a NaN and a negative to zero, and it ends in a float-to-integer `as` cast,
/// which SATURATES: a finite `1e300` on the wire is `u64::MAX` minor units. A
/// signed payload naming it books a debt of eighteen quintillion, and the
/// conservation sum in the audit — which runs on the commit path, on every
/// node — overflows on the next live contract. This is the bound that refuses
/// such an amount BEFORE the cast, where the refusal is still possible.
///
/// Its value is where the ledger's own boundary stops being exact. The wire
/// carries major units as an `f64` and the ledger stores minor units, so every
/// amount makes the trip `to_minor(from_minor(u))`: a view leaves as a float
/// and comes back in the payload that pays the row off. That trip is two
/// roundings of at most half an ulp each, so the figure that returns is within
/// `u * 2^-52` of `u` — under `2^51` that is less than half a minor unit and
/// the trip is the identity, and above it it is not. Measured on the octave
/// above: 7% of minor values between `2^51` and `2^52` come back a different
/// number, and 16% of those between `2^52` and `2^53`. A debtor paying the
/// exact figure the ledger served them is then told they have over-paid, or
/// pays in full and leaves a residue.
///
/// `2^51 - 1`, so the argument is strict. It leaves room for 8,192
/// ceiling-sized amounts in a `u64` sum, which the audit's own `u128` sums
/// then make moot. Structural rather than governed: a governed figure would
/// move with re-denomination, and this bound is a property of the number
/// format.
pub const MAX_AMOUNT_MINOR: u64 = 2_251_799_813_685_247;

/// Per-epoch stake decay, as `STAKE_DECAY_NUM / DECAY_DEN`.
///
/// Standing reflects present backing, so an edge fades unless trade renews it.
/// At this ratio an unrenewed edge halves in about a year (346 epochs) and
/// keeps 83% after a quarter, at every size, since the part of a stake below a
/// minor unit is carried (`flow::Remainders`): floored to whole units an epoch,
/// `w x 998 / 1000` was `w - 1` for every stake of 500 units or less, and 1.00
/// was gone in 100 epochs. Slow enough that a member who trades by the
/// season, selling at harvest and buying through the winter, meets the next
/// season with most of its standing, and still fading, so backing nobody
/// renews is down to a quarter in two years. Halving in thirty epochs, the
/// minimum term, the swarm's honest communities covered 55% of trade where a
/// half-life of 138 covered 71%, and the growing ones saw their covered share
/// FALL through the year; a year's half-life is the genesis value because a
/// community's trade is seasonal before it is daily.
pub const STAKE_DECAY_NUM: u64 = 998;
pub const DECAY_DEN: u64 = 1000;
/// The most one enactment may move `ParamKey::StakeDecay`, per `DECAY_DEN`,
/// from the ratio in force.
///
/// **The one dial whose damage outlives its undo.** Decay drops an edge it
/// takes to nothing, and an edge gone is standing gone, not paused: voted to
/// the floor of its range in one enactment, the ratio takes a backing of 1,000
/// to 42 in thirty epochs, and the cooldown keeps the vote that would move it
/// back closed until nothing is left to restore. Ten per thousand an enactment
/// keeps every step inside one cooldown of recoverable: at 988 an unrenewed
/// edge keeps a third of itself through the cooldown, and the next enactment
/// may move the ratio back as far as the last one moved it. Asked at the
/// proposal and at the enacting assent, as the re-denomination band is.
pub const STAKE_DECAY_STEP: u64 = 10;

/// Operation-bond unit, as a FRACTION of `BASE_CAPACITY` rather than an
/// absolute amount, so the genesis bond survives re-denomination unchanged in
/// real terms (the params field it seeds is itself rescaled). One per cent:
/// what a write beyond the free allowance encumbers of its payer's headroom
/// for `BOND_RELEASE_EPOCHS`. It prices WRITES only; a seat has a unit of its
/// own (`SEAT_UNIT_FRACTION`).
pub const BOND_UNIT_FRACTION: f64 = 0.01;
/// **The seat unit**, as a FRACTION of `BASE_CAPACITY`: what one row holds of
/// its sponsor's reach on the seat layer, for the life of the row. One per
/// cent, the bond fraction's genesis value, so a seed of 1,000 seats a hundred
/// rows (`just size-seed`) and a founding membership of M needs a seed of M
/// units before any credit is sized. Governed apart from the bond
/// (`ParamKey::SeatFraction`, in (0.001, 0.10)): a vote halving it doubles the
/// rows a seed carries and leaves the price of every write where it was, and
/// one moving the bond leaves the seats where they were.
pub const SEAT_UNIT_FRACTION: f64 = 0.01;
/// **The fraction φ of what a payer may confer that one stake carries**
/// (`ParamKey::StakeFraction`, in (1/16, 1), one off): a payment stakes its
/// debtor by the least of what it paid down and φ of the payer's conferrable,
/// so what a seed member's seed reaches through any one payee is at most φ of
/// the seed, through a path k hops deep φ^k of it, and deploying a seed takes
/// at least 1/φ payees. Stakes are only ever smaller for it, so the cut and
/// the Sybil bound stand. One half, measured: in the swarm and the sizing
/// rehearsal it bound nothing a quarter bound and moved covered credit by under
/// two per cent, where a quarter cut a fifth of it in the adversarial mix.
/// Moved within `DIAL_STEP_FACTOR` of the value in force an enactment.
pub const STAKE_FRACTION: f64 = 0.5;
/// **How far one enactment may move a dial measured as a ratio of itself**:
/// `ParamKey::CoverHorizon`, `ParamKey::BondFraction`,
/// `ParamKey::SeatFraction` and `ParamKey::StakeFraction` each move within
/// this factor of the value in force, up or down. A horizon cut from a year to a month in one vote leaves
/// every producer's season to the seller's own signature, and a bond or a seat
/// unit raised tenfold prices members out of writing or out of seating, while
/// the cooldown keeps the vote moving it back closed for a season; halving or
/// doubling, every value a dial passes through is one the next vote can undo.
pub const DIAL_STEP_FACTOR: f64 = 2.0;
/// The most one enactment may move `ParamKey::FadeTerms`, in terms, from the
/// window in force: from four terms to one in one vote runs every listed
/// holder's next negative debt down four times as fast.
pub const FADE_TERMS_STEP: f64 = 1.0;
/// Free transitions per member per epoch (the allowance `A`).
///
/// This is what carries a new account. Capacity starts at zero and an account
/// with no backing can bond nothing, so the allowance — not the bond — is what
/// lets somebody who just joined transact at all.
pub const BOND_FREE_ALLOWANCE: u32 = 32;
/// Epochs a bond stays encumbered before it releases (`T_b`).
pub const BOND_RELEASE_EPOCHS: u64 = 1;
/// Consecutive saturated epochs before a member's bonds may be forfeited
/// (`F`). A member is saturated in an epoch iff the gate DENIED it at least
/// once in it, whatever it wrote after; an epoch with no denial resets the
/// count (`State::begin_block`).
pub const BOND_FORFEIT_EPOCHS: u64 = 3;
/// Risk sigmoid midpoint K (client-advisory only) and the claim pin.
pub const RISK_K: f64 = 0.75;
pub const K_CLAIM: f64 = 20.0;
/// Arbitration panel size cap.
pub const N_ARB: u32 = 16;

/// Governance: adoption threshold and cooldown.
pub const THETA_ADOPT: f64 = 0.5;
/// The adoption threshold for a proposal that changes WHO ORDERS THE LEDGER:
/// two thirds of the external seed, against a half for everything else.
///
/// At one threshold for every kind, whoever holds half the seed can — alone,
/// and in one epoch — remove every other validator down to the ledger's own
/// floor and suspend anyone who objects. The parameters are recoverable: a
/// constant moved too far is moved back by the same door, inside its
/// constitutional range, and every value in that range is one the ledger keeps
/// working at. The validator set is not recoverable in the same way, because
/// the coalition that holds it decides which blocks exist, including the ones
/// that would undo it.
///
/// Two thirds because that is the bar the consensus below it already uses: a
/// BFT quorum is `2f + 1` of `3f + 1`, so a set that can be changed by less
/// than two thirds can be changed by a minority the protocol was already
/// willing to tolerate as faulty. Written as a decimal rather than `2.0 / 3.0`
/// so the paper's constant table can read it (`scripts/paper-constants.py`) and
/// so every node computes the same bits from the same source text.
///
/// Frozen exactly like `THETA_ADOPT` — no `ParamKey` reaches either — because
/// a constant that guards amendment must not be amendable through the door it
/// guards.
pub const THETA_ADOPT_VALIDATOR: f64 = 0.6666666666666666;
pub const GOV_COOLDOWN_EPOCHS: u64 = 90;
/// **Terms a lent leg may stand unpaid past its date before its seed member
/// votes with what is left.** A seed member's vote is its declaration, less
/// what the levy lent of its legs and it has left unpaid more than this many
/// terms past their dates (`State::live_seed_minor`): the leg had its term to
/// be paid by what the seed member sells, the term of slices the levy lends it
/// over, and two more, so at the genesis term the franchise moves a quarter
/// after the leg's date, the governance cooldown. A defaulted founder does not
/// keep the vote for ever, and nobody imposes the discount: it is the seed
/// member's own unpaid debt, and it is undone by the member alone, the day it
/// repays. A count of terms, so it survives re-denomination.
///
/// **Three readers, one notice.** The same three terms are how long an act
/// the live roll carries only because seed members fell silent waits before
/// it takes effect (`apply::wait_on_silence`, `apply::silence_wait_epochs`):
/// a lapsed member has a full season to notice and sign, and any signature
/// counts it again. And they are how long a chain must stand still before
/// its recovery is carried by more than half of the live roll rather than
/// two thirds (`edet_node::recovery`), which tells a third of the power away
/// from one gone.
pub const LEVY_FRANCHISE_TERMS: u64 = 3;
/// **Terms a seed member may go without a signature before its vote
/// lapses.** A seed member votes with nothing while the epoch is past
/// `Member.last_signed_epoch` plus this many of the chain's terms
/// (`State::live_seed_minor`), so a founder that has gone silent, dead or
/// keyless, stops standing in the denominator of every vote, the
/// two-thirds acts above all, and its next applied signature restores its
/// weight at once; an act carried only because of the lapse waits
/// `LEVY_FRANCHISE_TERMS` more before it takes effect, the notice the lapsed
/// member gets. Twelve: a year at the genesis term, which a seasonal
/// institution outsigns many times over, since one assent, one restated
/// declaration or any trade is a signature. Only the vote reads it; the
/// declaration keeps cover, the floor, the seats and the room a default
/// locks. A count of terms, so it survives re-denomination.
pub const FRANCHISE_SILENCE_TERMS: u64 = 12;
/// Seed-amendment rate β: how much external seed one epoch may admit, as a
/// fraction of the external seed already tracked.
///
/// Dimensionless, like every governed constant, so it survives
/// re-denomination untouched. It is the bound that preserves the security
/// SHAPE of §Governance: a capacity-majority can still assent to a phantom
/// commitment — no rule stops a community lying to itself — but the bound
/// turns an explosion into a slow, public, attributable leak, during which
/// the only real victims (lenders, who must still choose to deliver goods
/// against the inflated figure) can simply stop extending credit.
///
/// Its base is the EXTERNAL seed and never the declared total, which is the
/// whole security content of the number: §Standing's declared total inflates
/// geometrically from inside the community (seed 100, twelve joiners, 409,600
/// declared), and a rate computed on it would convert that inflation into
/// amendment headroom.
pub const SEED_RATE: f64 = 0.02;
/// Re-denomination band: max |ln pi| per event.
pub const REDENOM_BAND_LN: f64 = 0.5;
/// The band's lower edge as a factor, `e^-REDENOM_BAND_LN` to the double: a
/// proposed `num / den` is compared with it and `REDENOM_BAND_HI` after one
/// IEEE division, so no transcendental runs on the commit path.
pub const REDENOM_BAND_LO: f64 = 0.6065306597126334;
/// The band's upper edge as a factor, `e^REDENOM_BAND_LN` to the double.
pub const REDENOM_BAND_HI: f64 = 1.6487212707001282;

/// The length of an epoch, in seconds — a constant of the PROTOCOL, not a
/// choice a community makes.
///
/// `epoch_at(unix_secs)` is the CALENDAR day: day N names the same stretch of
/// time in every community there is, so a client reading a day can place it
/// without asking anybody. The LEDGER's epoch is that day less the days the
/// chain did not run (`State::begin_block`, `State::pauses`): a calendar day
/// in which no block committed is no ledger day, so every date the ledger
/// keeps — a maturity, a slice of the levy, a part's stamp, the vote's lapse,
/// an envelope's window — counts the days the chain ran, and a halt postpones
/// nothing relative to anything else. `State::calendar_epoch` turns a ledger
/// epoch back into its day.
///
/// A community wanting a different rhythm has the dials that actually mean
/// that: `stake_decay` for how fast standing fades, and per-contract maturity
/// for how long credit runs. Neither is the clock.
pub const EPOCH_SECS: u64 = 86_400;
/// **How long after its day an epoch begins**: calendar day N starts at
/// `N × EPOCH_SECS + EPOCH_OFFSET_SECS`.
///
/// A block's time is its proposer's clock, which a voter accepts up to the
/// node's `MAX_FUTURE_SKEW_SECS` ahead of its own, and the block that crosses a
/// boundary is the one that marks the day's matured obligations in default.
/// Were epoch N to begin at `N × EPOCH_SECS`, a proposer running that far fast
/// would close the day ten minutes before midnight, and a settlement both
/// parties signed at 23:52 would reach a row the sweep had already expired.
/// Offset by at least the skew, no block an honest two thirds voted for ends a
/// day before it has ended by their own clocks: the proposer's discretion over
/// the boundary still exists, and it is spent after midnight, where it catches
/// nobody who acted before the date on the claim.
///
/// Consensus, unlike the skew, which is each voter's policy: the node asserts
/// `MAX_FUTURE_SKEW_SECS <= EPOCH_OFFSET_SECS` at compile time, so the skew can
/// be lowered freely, and moving THIS constant re-dates every block a chain
/// has committed.
pub const EPOCH_OFFSET_SECS: u64 = 600;
/// The CALENDAR day a unix time falls in: day N runs from `epoch_start(N)`
/// to `epoch_start(N + 1)`. The one conversion from a clock to a day; every
/// caller goes through it. The ledger's epoch is this day less the days the
/// chain did not run (`State::begin_block`), and only on a chain that never
/// halted are the two one number.
pub const fn epoch_at(unix_secs: u64) -> u64 {
    unix_secs.saturating_sub(EPOCH_OFFSET_SECS) / EPOCH_SECS
}
/// The first second of calendar day `n`: `n` whole days after the unix
/// epoch, plus `EPOCH_OFFSET_SECS`. Inverse of `epoch_at` on its range. A
/// LEDGER epoch's first second is `State::epoch_start`, through the days
/// paused before it.
pub const fn epoch_start(n: u64) -> u64 {
    n.saturating_mul(EPOCH_SECS).saturating_add(EPOCH_OFFSET_SECS)
}
/// **The community's term at genesis**, in epochs, unless the ceremony names
/// another (`genesis init --term`, `Params::min_maturity_epochs`): the
/// shortest maturity a purchase may name, the term a substitution leg falls
/// due in, and the unit a part of negative debt is stamped in (§Medium:
/// `FADE_TERMS` terms ahead of its creation). One number, because a negative
/// debt is the other face of a debt that falls due a term after it was written.
/// Genesis data and no governed dial: it dates every claim already written.
pub const MIN_MATURITY_EPOCHS: u64 = 30;
/// **How many terms ahead a part of negative debt is stamped**, at genesis:
/// the window a listing runs the part down over, and past which the part is
/// parked: the levy for a default's legs lends from parked parts before any
/// younger balance but a seed member's (`sale::levy_order`), and a covered
/// debt falling due unpaid is carried by them (`sale::carry`). Governed
/// (`ParamKey::FadeTerms`) from one term to four: below one, a listing runs a part down before the debt it was paid
/// for falls due; above four, a listing carries its beneficiaries too slowly
/// to matter and every member's list of parts, one per epoch of the window
/// ahead, lengthens. A part keeps the stamp it was created with
/// (`Member.pos_parts`), so a vote reaches no negative debt already held.
/// Three at genesis: a quarter at the genesis term, the time a listed seller
/// has to spend what it was paid before its listing has run the part down.
pub const FADE_TERMS: f64 = 3.0;
/// **How many terms out a substitution writes its leg**: the seed member's own
/// debt for its share of a default, paid by what it sells, and lent by the
/// levy only once it falls due unpaid. Two, measured: where defaults are paid
/// back, a payment reaches the leg before the levy lends, and the levy's lend
/// and hand-back fell by 86% in the municipality scene against one term; a
/// third term takes most of the rest and keeps a seed member that owes voting
/// whole for one term more.
pub const LEG_TERMS: u64 = 2;
/// **The shortest term a ceremony may choose.** Two weeks, so every window
/// read against the term fits inside it: a debt the member's note names as
/// due soon (7) is due inside one term.
pub const MIN_TERM_EPOCHS: u64 = 14;
const _: () = assert!(MIN_TERM_EPOCHS <= MIN_MATURITY_EPOCHS);

/// Guardian threshold minimum; veto window (epochs).
pub const GUARDIAN_MIN: u32 = 2;
pub const VETO_WINDOW_EPOCHS: u64 = MIN_MATURITY_EPOCHS;
/// Ceiling on any epoch horizon a transaction may name for itself — a
/// contract's maturity, an arbitration window, a guardian veto window.
pub const MAX_HORIZON_EPOCHS: u64 = 10_000;
/// The cover horizon at genesis, in epochs: how far past its ACCEPTANCE a
/// claim may mature and still hold a reservation. Governed
/// (`ParamKey::CoverHorizon`) between the chain's term and
/// `MAX_HORIZON_EPOCHS`: past the horizon a purchase is booked as an IOU
/// the seller carries, on the seller's own signature, and a covered row is
/// never extended, so the way to keep credit covered longer is to pay it
/// down and buy again against the current cut. A year: the cycle the medium
/// is built for is a producer's, inputs bought on the community's cover and
/// the harvest paying them down, and a season is up to a year, which a
/// shorter horizon would leave to the seller's own signature. The cost is
/// the seed's: a performing claim locks a seed member's seed for up to a
/// year, which is what the seed is sized against (`just size-seed`); a
/// community whose trade turns faster votes a shorter horizon.
pub const COVER_HORIZON_EPOCHS: u64 = 365;
const _: () = assert!(MIN_MATURITY_EPOCHS <= COVER_HORIZON_EPOCHS);
/// Ceiling on any single validator's voting power.
pub const MAX_VALIDATOR_POWER: u64 = 1_000_000;
/// The validator floor a chain founds with when its genesis names none — the
/// dev chain's. One, because a solo harness chain is a legitimate thing to
/// run.
///
/// The floor the ledger enforces is `Params::min_validators`, genesis data
/// the ceremony writes: `MIN_VALIDATORS_REAL_CHAIN` for a real chain, this
/// for the dev one. Every removal path — `Exit`, a suspension, a
/// `ValidatorPower` of zero — refuses to leave fewer standing.
pub const MIN_VALIDATORS: usize = 1;
/// The floor for a chain that is not the dev chain: **4**, founded with and
/// then held by the ledger.
///
/// BFT tolerates `f` faults out of `3f + 1`, so a set of 4 is the smallest
/// that tolerates one — and one is the smallest number of faults worth
/// designing for, since a set that tolerates none is a single point of failure
/// wearing a quorum. At 1, 2 or 3 validators the safety argument every
/// certificate in this tree rests on is vacuous.
///
/// Decided at `genesis init`, because the state machine has no way to know
/// which kind of chain it is running and the ceremony does; written into
/// `Params::min_validators`, because a floor the ceremony alone held bound
/// the founding and nothing after it — a four was a three on one member's
/// free `Exit`, on no vote at all.
pub const MIN_VALIDATORS_REAL_CHAIN: usize = 4;
/// Client wallet default thresholds (advisory). A purchase the buyer's capacity
/// covers whole is signed for a buyer scoring at or below `WALLET_ACCEPT` and
/// held for the member above it, never declined on the score; one that would
/// leave the seller an IOU is held, and declined at or above `WALLET_REJECT`.
pub const WALLET_ACCEPT: f64 = 0.40;
pub const WALLET_REJECT: f64 = 0.80;
/// Hard ceiling on epochs a single block may close. A chain caught up with
/// the clock closes at most one a block, since a day with no block is a pause
/// and not a day (`State::begin_block`), so what this bounds is a fresh
/// chain's climb from epoch 0 to the day, some 20,000 epochs over its first
/// blocks, and a block whose timestamp is wildly out of range (a poisoned
/// WAL, a bug upstream of the timestamp rule), which would otherwise turn one
/// `apply` call into an unbounded loop: a structural net, turning an
/// unbounded hang into a shrug.
pub const MAX_EPOCH_ADVANCE_PER_BLOCK: u64 = 10_000;
/// **The longest ring of defaults the epoch sweep will net**, in hops.
///
/// Ring discovery is a bounded depth-first walk over the strongly connected
/// components of the defaulted book, one hop to a pair of members. This bound
/// is the walk's DEPTH: it keeps a ring a short one and the recursion a
/// constant. What the walk COSTS is bounded by `NETTING_MAX_VISITS_PER_EPOCH`,
/// not by this: the number of paths of this depth grows with the book.
///
/// Eight because netting is worth most where it is common, and a ring of
/// obligations that closes at all closes short: A owes B who owes C who owes A
/// is the shape trade produces. A longer one is not refused as illegitimate —
/// it is simply not found, and the parties may still repay by a sale.
pub const NETTING_MAX_RING: usize = 8;
/// **How many rings one epoch boundary nets.**
///
/// Netting is zero-priced and permissionless — nobody signs it — so it must be
/// bounded per sweep like every other crank. What is not netted this epoch is
/// still there next epoch: the precondition is a property of the book rather
/// than of a moment, and every ring netted destroys its own (at least one hop
/// closes), so a sweep cannot repeat one.
pub const NETTING_MAX_RINGS_PER_EPOCH: usize = 64;
/// **How many hops one epoch boundary's ring search may examine**, every start
/// and every ring of the sweep together.
///
/// The search is zero-priced and permissionless, and a book of defaults is
/// anything its debtors made it, so the work of a sweep has to be bounded by a
/// constant and not by the book's shape: parallel rows between a pair are one
/// hop (`apply::net_rings`), a book with no cycle is not searched, and the walk
/// follows only a hop with a way back to its start inside the depth, so a
/// component with no short ring costs each start its backward search and its
/// first hop; what is left, a component of many thousands of such hops, is
/// spent here. When the examinations are spent the sweep stops and keeps no
/// cursor, so the state carries nothing for it: the starts are searched in an
/// order the epoch draws afresh at every boundary, and a ring the sweep did
/// not reach is reached at a later one.
pub const NETTING_MAX_VISITS_PER_EPOCH: u64 = 1_000_000;

/// Longest validity window a transaction may claim, in epochs. Bounds the
/// replay cache: no applied transaction id is retained longer than this many
/// epochs past the epoch it was applied in.
pub const MAX_TX_LIFETIME_EPOCHS: u64 = 30;

/// **The longest a pass may live**, in epochs: the ceiling of the governed
/// pass life, and the shortest the governed cover window may be
/// (`COVER_WINDOW_EPOCHS`), so cover is held for an offline purchase at least
/// as long as any pass it was signed under could still be shown. The ledger
/// reads no pass: an offline purchase names the epoch its pass was read at,
/// and its window ends no later than `MAX_TX_LIFETIME_EPOCHS` past that epoch
/// (`sale::count`).
pub const MAX_PASS_LIFE_EPOCHS: u64 = 7;

/// **The pass life at genesis**, in epochs (`ParamKey::PassLife`): how long
/// after the epoch it was read at a pass the validators sign stays good for an
/// offline seller to sell on. Governed between one epoch and
/// `MAX_PASS_LIFE_EPOCHS`; only a validator signing a pass and a wallet
/// judging one read the dial.
pub const PASS_LIFE_EPOCHS: u64 = 3;

/// **The cover window at genesis**, in epochs (`ParamKey::CoverWindow`): how
/// long after the epoch its pass was read an offline purchase still draws
/// cover in the order of its buyer's count, and holds back what it claims
/// from the buyer's later offline purchases. Ordered after it, the purchase
/// is booked as an IOU with no cover and claims nothing (`sale::count`).
/// Governed between `MAX_PASS_LIFE_EPOCHS`, so it outlasts every pass, and
/// `MAX_TX_LIFETIME_EPOCHS`, past which no offline purchase is booked at all.
pub const COVER_WINDOW_EPOCHS: u64 = 7;

/// **The most free installments an obligation may be discharged in.** A
/// partial payment is a repayment, and free, only if the row it stops on takes
/// at least this fraction of the original amount; below it the sale still nets
/// and pays its bond, and the payment that closes the row is any size.
///
/// A repayment is free, and "bounded by the amount on a row that was bonded
/// when it was created" is the sentence that prices it. An uncovered amount
/// is bounded by nothing but the ingress ceiling, so without the floor one
/// allowance slot buys `2^51` free repayments of one minor unit — each a
/// durable replay id, and on a covered row each a re-hold on every validator.
/// Pricing the repayment by class instead would refuse a member at their
/// ceiling paying in parts, which is
/// the absorbing default the schedule exists to prevent; a floor on the SHARE
/// bounds the count and leaves the recovery path free. A five-year monthly
/// plan is sixty installments.
pub const MAX_INSTALLMENTS: u64 = 128;

/// How long a CLOSED obligation — settled, transferred, or cured — is kept in
/// the ledger before the epoch sweep drops it, counted from its creation and
/// never shorter than its own arbitration window.
///
/// **A closed row is a stock nothing else retires.** It is hashed into the
/// state root on every block, walked by every sweep, and served by the views,
/// while the only thing it still answers is "this was paid" — which the block
/// history already records, and which the stake the settlement conferred
/// already reflects. An inclusion proof taken while the row was live stays
/// valid against the root it was taken against, because a leaf salt binds the
/// snapshot it belongs to.
///
/// A year. Long enough that a dispute over a settled trade has an on-ledger
/// row for as long as anybody is plausibly still arguing about it, and short
/// enough that the book does not grow without bound.
pub const CLOSED_RETENTION_EPOCHS: u64 = 365;

/// How long a row that holds nothing is kept before the epoch sweep retires
/// it, counted from the epoch it was seated in.
///
/// **A seat is the one bond that does not return, because a row is a stock —
/// and a row that is empty is not one.** Empty is a property nobody can
/// impose on another member: an edge into a row is written by a creditor
/// settling with it, a contract by both parties, a bond by the member, a
/// seed by a ceremony, and the sweep asks for all of them to be gone —
/// every stake in either direction at the establishment floor or above, or
/// carrying a reservation, every contract in any status, every bond,
/// default, seed, vote, pending rotation and every reference from a panel, a
/// proposal or a guardian roll — so the rule is not a lever anyone can pull,
/// and a member keeps their row by trading, which is what a row is for. A
/// stake under the floor names nobody and goes with the row. What
/// retirement gives back is the seat, to the sponsor's reach, and the key,
/// which a later trade may seat again for the price of a seat.
///
/// Without it a community that seated its ceiling holds its dead for ever: at
/// a churn of a fifth a year, two fifths of its rows are alive in year four
/// and nobody can be seated until a ceremony. What a farm gains by it is
/// nothing it can use — a row the farm lets go empty was carrying no
/// allowance and no capacity, and the seats it returns re-seat at most the
/// same live count — so the bound on live rows holds and the total seated
/// over time is bounded by the ceiling times one plus the run's length over
/// this window.
///
/// A year: the same window a closed obligation is kept, which is the last
/// thing that names a row after its last trade. Decay is exact at every size,
/// so a stake of one denomination unit stands above a minor unit for about
/// 2,300 epochs; what lets the window churn is the floor: a stake of 100.00
/// halves to the establishment floor of 50.00 in 347 epochs (ln 2 / 0.002),
/// inside the year, so a newcomer seated on one such purchase and nothing
/// since is retired at the first boundary past it.
pub const ROW_RETENTION_EPOCHS: u64 = 365;

/// How many of a seller's buyers a seat drawn for the seller asks before it
/// refuses (`State::drawn_sponsor`), most recent obligation first.
///
/// Each is one flow on the seat layer, and a seating trade the gate refuses
/// charges nothing, so the search is bounded rather than the book. A seller's
/// newest customers come first, so a buyer whose reach has run out falls
/// behind the next one who buys.
pub const DRAW_CANDIDATES: usize = 4;

/// How long a proposal is kept after it stops being actionable: an enacted one
/// past this, and one nobody carried past this from the epoch it opened.
///
/// Same reasoning as `CLOSED_RETENTION_EPOCHS`, on the other permanent row a
/// member can write. An enacted proposal changes nothing by staying — the
/// change is in `Params` and the cooldown is in `last_amend_epoch` — and an
/// un-enacted one that has sat unassented for a year is not going to carry.
/// One that waited on silence is kept this long past the end of its wait,
/// enacted or not (`apply::prune_closed_rows`): an act enacted at a boundary
/// has no transaction in any block, and its row is the record that it did.
pub const PROPOSAL_RETENTION_EPOCHS: u64 = 365;

/// How many calendar days a partner's send waits on this ledger before a
/// refusal of it may be recorded (`CorridorRefuse`): the days the recipient
/// has to mirror it, and the partner to be read. A mirror inside the wait
/// still applies; a refusal inside it is refused. Counted in calendar days
/// (`State::calendar_epoch`) on both sides, the one clock two ledgers share.
pub const CORRIDOR_WAIT_DAYS: u64 = 3;

/// **How many of the partner's sends a corridor handles out of order**: a
/// mirror or a refusal applies to any number in `[next_mirror, next_mirror +
/// CORRIDOR_WINDOW)` the ledger has not handled, each number once, and the
/// watermark moves past the prefix handled whole (`Corridor.next_mirror`,
/// `Corridor.refused`, `Corridor.entered`). A send nobody signs for holds its
/// own place and no other's: the sends behind it are mirrored around it, and
/// it is refused after its own wait, counted from the later of its day and the
/// day its number entered the window.
///
/// The window bounds three stocks. On the ledger, what a corridor keeps ahead
/// of its watermark: the refused numbers and the mirrored records, at most
/// this many; on a node, the pending entries it holds for one corridor, one
/// per number, at most this many; and the pages of the partner's line a node
/// reads in one poll. A line is this deep before a stuck prefix stops new
/// numbers entering it, and then the line moves as the refusals land, each on
/// its own day. 1,024 is more than three days of a send every five minutes to
/// beneficiaries who never sign, which is what the wait admits before the
/// refusals move the line; a flood past it waits on them without stalling the
/// numbers inside.
pub const CORRIDOR_WINDOW: u64 = 1_024;

/// **How long a corridor trusts the partner's validator set it recorded**, in
/// epochs from the epoch it was recorded or last read again
/// (`Corridor.recorded_epoch`): the opening, a repointing and every accepted
/// set update write it. Past it nothing the recorded keys attest is evidence
/// for a mirror, a forward, a refusal, a settlement or a unit update
/// (`ET-COR-017`), so keys a partner rotated away from, or leaked, stop
/// counting once nobody has read the set again. Reading it again needs only
/// the same set at a higher partner height (`CorridorSetUpdate`), which the
/// node's corridor service does at half this period; a set that outran the
/// record is followed by the two-thirds repointing. One governance cooldown.
pub const CORRIDOR_TRUST_EPOCHS: u64 = 90;

/// **How many chains a corridor send may route on to past the partner**
/// (`CorridorSend.route`): each is a hub that forwards the payment on its own
/// corridor to the next, the last the chain the beneficiary is paid on. Three
/// is a spoke, a hub, a hub and a spoke: enough for ten thousand ledgers to
/// reach each other through hubs joined to hubs, and few enough that a
/// payment's refusal walks back in a handful of settlements. Every hop costs
/// the sender a crossing's latency, a hub row's standing and, on a dead end,
/// that hub's wait.
pub const MAX_ROUTE_HOPS: usize = 3;

/// **A send in flight is STALE once it is older than this many calendar
/// days**: its beneficiary has not signed within a day of it, so it is
/// holding a place in the partner's window for the wait, which is what the
/// cap below counts. A fresh send is bounded by its funding alone.
pub const STALE_SEND_DAYS: u64 = 1;

/// **The most stale sends one member may have waiting on one corridor**
/// (`ET-COR-012`): a payment nobody can mirror holds its place in the
/// partner's window for the wait, so what one member can put there is
/// bounded, while a merchant or a payroll pays as many people across as it
/// can fund.
pub const MAX_STALE_SENDS: usize = 2;

/// **The most stale forwards one corridor row may have waiting on one
/// corridor**, as the sender of a hub's onward sends for one partner's
/// members: the hub cannot tell that partner's members apart and the partner
/// caps each of them at `MAX_STALE_SENDS`, so a row is bounded per
/// originating partner instead.
pub const MAX_STALE_FORWARDS: usize = 64;

/// **A hub's onward send is lost this many calendar days sooner for every
/// hop the payment has already made** (`corridor::lost_day`): a forward with
/// `r` chains still ahead is lost `(MAX_ROUTE_HOPS − r) × this` days before
/// `CLOSED_RETENTION_EPOCHS`, so the last hop's send is given up first, its
/// loss read as a refusal by the hop before, and so on back to the sender,
/// whose own ledger refunds it before it would have lost the send itself. A
/// week is a poll, a block and a settlement many times over, and three of
/// them are three weeks of a year.
pub const FORWARD_LOST_LEAD_DAYS: u64 = 7;

#[cfg(test)]
mod band {
    use super::*;

    /// **The band's factors are `e^∓0.5` to the double**, the two figures the
    /// commit path compares a proposed factor with in place of a logarithm.
    ///
    /// Mutation that bites: move either literal by one unit in the last place.
    #[test]
    fn the_band_edges_are_the_exponentials_of_its_half_width() {
        assert_eq!(REDENOM_BAND_LO.to_bits(), libm::exp(-REDENOM_BAND_LN).to_bits());
        assert_eq!(REDENOM_BAND_HI.to_bits(), libm::exp(REDENOM_BAND_LN).to_bits());
    }
}
