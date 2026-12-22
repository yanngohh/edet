//! Named rejection codes. Every code here is REACHABLE and has at least one
//! regression test in `crates/state/tests/`.
//!
//! Both halves are the claim. `ET-CTR-003` ("not a party") and `ET-GOV-002`
//! ("unknown parameter") lived here for a release without a single `return`
//! naming either: the first was answered by requiring both parties' signatures,
//! the second by making `ParamKey` an enum, so each was closed by construction
//! and the constant outlived the check. A published code no path can produce is
//! worse than none — it is a documented behaviour that never happens, and the
//! client translated it into six languages. They are gone, translations with
//! them. Do not add a code before the `return` that uses it.

pub type Code = &'static str;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error(pub Code);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for Error {}

pub type Res<T> = Result<T, Error>;

/// A key already spoken for — by a member, or by a rotation waiting out its
/// veto window. Naming it as a party resolves to its holder; it can never seat
/// a second account on it.
pub const ET_ADM_DUP_KEY: Code = "ET-ADM-002";
/// A malformed key list: empty, or longer than one account may hold
/// (`MAX_KEYS_PER_ACCOUNT`). `RotateRequest` is the one transition that writes
/// a key list, so it is the one that has to carry the bound. A corridor send
/// naming a key that is no point on the curve is refused with it too: nobody
/// could ever sign for that beneficiary.
pub const ET_ADM_BAD_KEYS: Code = "ET-ADM-003";
// ET-ADM-004 was the account-creation burst bound: a LEDGER-WIDE per-epoch
// counter on an unbonded transition, so whoever filled it first shut
// onboarding for everybody at zero cost. Retired with `OpenAccount` itself
// — an account is seated by the bonded trade that names it,
// and the bond is the bound. The code is deliberately not reused: a stale
// client asserting on it should find nothing rather than something else.
/// A key a rotation retired rode on an envelope. It still names its account
/// (`Member.retired_keys`) and signs for nobody, so the node's ingress refuses
/// an envelope that carries a signature by one before it spends a token; at
/// consensus it bills, seats, stamps and stakes nothing
/// (`State::member_signing`), and an envelope it was the only payer of is
/// refused as unpayable.
pub const ET_ADM_RETIRED_KEY: Code = "ET-ADM-005";
/// A consensus key whose proof of possession does not verify: the key's own
/// signature over the chain id and the registering member's address
/// (`possession::consensus_key_message`), checked strictly. A key is parked in
/// the ledger's public state only by the party that holds it, so a published
/// key cannot be registered, or squatted on, by anybody else. A retirement
/// (`key: None`) carries no key to prove and a proof of zeros.
pub const ET_ADM_BAD_PROOF: Code = "ET-ADM-006";
pub const ET_MEM_UNKNOWN: Code = "ET-MEM-001";
pub const ET_MEM_NOT_ACTIVE: Code = "ET-MEM-002";
pub const ET_MEM_NOT_SIGNER: Code = "ET-MEM-003";
/// A Suspended seller's `Sale` would have the seller hold an IOU on the buyer.
/// Suspension leaves discharge open — a suspended member is paid for what it
/// sells, and the payment pays down what it owes — but extending credit
/// uncovered is *originating* it, which is what suspension revokes. Distinct
/// from `ET_MEM_NOT_ACTIVE` (which refuses an Exited seller outright): a
/// Suspended seller may sell, only not on its own credit.
pub const ET_MEM_SUSPENDED_NO_ORIGINATION: Code = "ET-MEM-004";

// The count (`sale::count`): what an offline purchase's terms claim of its
// buyer's count. Nothing about the count is refused past these two: a
// stretch the ledger already recorded, or one below the settled floor, is
// booked as an IOU.
/// A stretch no purchase can claim: one that starts past where it ends, one
/// longer than the purchase, or one that reaches past the highest count the
/// ledger records (`sale::count::MAX_COUNT`).
pub const ET_CNT_BAD_STRETCH: Code = "ET-CNT-001";
/// An offline purchase the ledger cannot take: a pass read at an epoch past
/// the one the ledger stands at, a window that ends past the longest an
/// offline purchase carries (`sale::count::OFFLINE_WINDOW_EPOCHS` from the
/// pass's epoch), no term or one outside the bounds a booked debt meets (an
/// offline purchase books what is left whatever it nets), arbiters named (an
/// offline purchase names no panel), or a party with no row: a first
/// purchase is never made offline.
pub const ET_CNT_OFFLINE: Code = "ET-CNT-004";

// Contracts
pub const ET_CTR_UNKNOWN: Code = "ET-CTR-001";
pub const ET_CTR_BAD_STATE: Code = "ET-CTR-002";
pub const ET_CTR_BAD_AMOUNT: Code = "ET-CTR-004";
pub const ET_CTR_MATURITY_TOO_SHORT: Code = "ET-CTR-005";
pub const ET_CTR_NOT_DUE: Code = "ET-CTR-006";
pub const ET_CTR_SELF_DEAL: Code = "ET-CTR-007";
pub const ET_CTR_MATURITY_TOO_LONG: Code = "ET-CTR-008";
/// A sale that names no term and books a remainder: more than the IOUs it nets
/// and the buyer's balance pay. A repayment in kind and a purchase that only
/// pays name no term, so the book moving under one (a same-day sale netting
/// the IOU first) leaves a debt with no due date, which is not a term too
/// short (`ET_CTR_MATURITY_TOO_SHORT`) but none at all.
pub const ET_CTR_NO_TERM_BOOKS: Code = "ET-CTR-009";

// Seed members (§Standing, §Stability)
/// A `DeclareSeed` that raises the declaration. **Every raise is refused**:
/// seed is seated by a ceremony (genesis, or a §Governance amendment) and by
/// nothing else, so this transition may only lower one.
///
/// The name is the cap it replaces. Capping a declaration by the declarer's own
/// CAPACITY keeps it from being a free signature — an account nobody backs has
/// capacity zero — and is a source of hollow cover in aggregate, because
/// capacity is what the community conferred: twelve joiners wash-backing each
/// other behind a seed of 100 reach a declared 204,900 and borrow 204,800 of
/// ledger-labelled COVERED credit against it.
pub const ET_SED_ABOVE_CAPACITY: Code = "ET-SED-003";
/// A withdrawal below the flow already committed through this seed member
/// (§Stability). Measured, when the floor was missing: one of six seed members leaving
/// a fully drawn community left capacity 12,500 against 15,000 outstanding.
pub const ET_SED_BELOW_COMMITTED: Code = "ET-SED-004";
/// An `Exit` by a member still carrying a declared seed. Leaving the
/// community and leaving the seed member role are two acts, and the second has
/// a floor the first must not be able to jump.
pub const ET_SED_STILL_DECLARED: Code = "ET-SED-005";
/// An `Exit` by a member that still guarantees a newcomer's open first
/// purchase, invited or bought from (`Contract::guarantor`). The loss of a
/// guaranteed row lands on its guarantor, and an exited row can never sell to
/// pay the leg it would owe, so the guarantee has to be spent or cleared (the
/// newcomer pays, or the cover goes) before the guarantor leaves.
pub const ET_SED_GUARANTOR: Code = "ET-SED-006";

// Seed amendments (§Governance)
/// An amendment beyond what this epoch may still admit: β × the external seed
/// tracked when the epoch opened, less what has already been admitted in it.
///
/// The base is the EXTERNAL seed and never the declared total, which is the
/// whole security content of the bound — §Standing's declared total inflates
/// geometrically from inside the community, and a rate computed on it would
/// convert that inflation into amendment headroom.
pub const ET_SEED_RATE: Code = "ET-SED-001";
/// A member assenting to their own seed amendment. The author of a
/// `SeedAmendment` IS its beneficiary (the kind names nobody), so their assent
/// is a vote on their own seed — and under a governance weight that counts a
/// seed member's declared seed, a dominant seed member could otherwise raise
/// themselves on their own weight, epoch after epoch, each raise enlarging the
/// weight that carries the next.
pub const ET_SEED_CONFLICTED: Code = "ET-SED-002";

// Pool

// Rotation
// ET-ROT-001 ("no guardians are registered") is retired and not reused: a
// rotation request counts the guardians' signatures before it answers anything
// of the guardian set, and a member with none is a threshold no signature
// meets (ET-ROT-002); a finalize answers one code whatever is missing
// (ET-ROT-004). A stale client asserting on it should find nothing rather than
// something else.
/// Fewer of the member's guardians signed a rotation request than its
/// threshold, a member with no guardians included: one code, so a caller who
/// is not a guardian learns nothing of the guardian set.
pub const ET_ROT_THRESHOLD: Code = "ET-ROT-002";
/// A veto with no rotation pending; the member signs it, so it is the
/// member's own answer.
pub const ET_ROT_NO_REQUEST: Code = "ET-ROT-003";
/// **No rotation is due to finalize**: the member has no guardians, no
/// request, or a request whose veto window is still open. One code for the
/// three, because the crank is anybody's and a second code would tell a
/// stranger which.
pub const ET_ROT_NOT_DUE: Code = "ET-ROT-004";
// ET-ROT-005 ("the rotation was vetoed") is retired and not reused: a veto
// deletes the request, so a finalize after one finds none due (ET-ROT-004)
// and a second veto finds nothing to veto (ET-ROT-003). A stale client asserting on it
// should find nothing rather than something else.
pub const ET_ROT_BAD_WINDOW: Code = "ET-ROT-006";
/// A seed member's guardians are seed members, and a guardian off the roll
/// counts for nothing: a threshold of guardians acts for the member, and a
/// seed member's acts carry the community's weight.
pub const ET_ROT_SEED_GUARDIANS: Code = "ET-ROT-007";
/// A rotation names a key that is not among the envelope's signers. A key a
/// rotation parks in public state is the account's next key, so the device
/// that holds it co-signs the request through the pending pool: parking
/// somebody else's published key would deny them the account and every
/// payment to it. Refused like any under-signed envelope: the bond is
/// returned and the id forgotten, so stripping the new key's signature off a
/// pending request kills nothing.
pub const ET_ROT_NEW_KEY_UNSIGNED: Code = "ET-ROT-008";

// Directed support (the codes keep their historical prefix)
pub const ET_CAS_BAD_WEIGHT: Code = "ET-CAS-001";
// ET-CAS-002 (self-listing) is retired and not reused: a share names another
// member, and what is not shared already pays the supporter's own debts, so a
// self entry is refused as a bad share (ET-CAS-001).
pub const ET_CAS_TOO_MANY: Code = "ET-CAS-003";
// ET-CAS-004 (approving a supporter who never listed you) is retired with the
// approval itself and not reused.

// Arbitration
/// The award crank on a row with no panel; the epoch sweep asks only rows
/// with one.
pub const ET_ARB_NO_TERMS: Code = "ET-ARB-001";
/// An attestation by a signer on no panel of the contract, whether the row
/// carries one or not: one code, so a signer learns nothing of which rows have
/// a panel.
pub const ET_ARB_NOT_PANEL: Code = "ET-ARB-002";
pub const ET_ARB_WINDOW_CLOSED: Code = "ET-ARB-003";
pub const ET_ARB_ALREADY_ATTESTED: Code = "ET-ARB-004";
pub const ET_ARB_ALREADY_AWARDED: Code = "ET-ARB-005";
pub const ET_ARB_BAD_TERMS: Code = "ET-ARB-006";
/// The award crank asked before the attestation window has closed. The award is
/// the median over every attestation the window received, so there is nothing
/// to take a median OF until it has run.
pub const ET_ARB_WINDOW_OPEN: Code = "ET-ARB-007";

// Lifecycle
pub const ET_LIF_OUTSTANDING_DEBT: Code = "ET-LIF-001";
pub const ET_LIF_OUTSTANDING_BONDS: Code = "ET-LIF-002";
/// An `Exit` by an active member still holding negative debt. It is a claim on
/// the community's future deliveries, and leaving with it would leave debts
/// owed to the community that nothing ever pays down. Spend it first. A
/// suspended member may not spend it, and leaves by giving it up to the
/// reserve (`apply::exit`).
pub const ET_LIF_HOLDS_BALANCE: Code = "ET-LIF-003";
/// An `Exit` by a member a panel still open names as a party: an award against
/// a member gone would be an IOU on a row that can never sell, and one to it a
/// negative debt it can never spend. Leaving waits for the panel's window,
/// which both parties agreed to, to close.
pub const ET_LIF_OPEN_PANEL: Code = "ET-LIF-004";
/// A second `Exit` before the first one's wait has run (`Member.exit_at`):
/// a pass the validators signed before the request may still carry a
/// purchase to the ledger until then, and the member leaving first would
/// leave its seller with a purchase the ledger refuses.
pub const ET_LIF_EXIT_NOT_DUE: Code = "ET-LIF-005";
/// A `Stay` by a member with no exit pending: there is nothing to call off.
pub const ET_LIF_NO_EXIT: Code = "ET-LIF-006";

// Validators
pub const ET_VAL_NOT_ELIGIBLE: Code = "ET-VAL-001";
/// Refused whenever removing a validator (via `Exit`, `Suspend`, or
/// `ValidatorPower { power: 0 }`) would drop the validator set below
/// `edet_kernel::constants::MIN_VALIDATORS`. See that constant's doc comment
/// for why the floor exists at all.
pub const ET_VAL_LAST_VALIDATOR: Code = "ET-VAL-002";
/// A `ValidatorPower` beyond `MAX_VALIDATOR_POWER`, or one that would make
/// the set's total voting power overflow the `u64` consensus sums it into.
pub const ET_VAL_POWER_TOO_HIGH: Code = "ET-VAL-003";
/// Voting power for a member who has registered no consensus key, or a
/// `SetConsensusKey { key: None }` from a member who still holds power.
///
/// A validator the ledger cannot name a signing key for is a validator no
/// certificate can be verified against, and `EdetValidatorSet::build` fails
/// closed rather than quietly returning a smaller set with a lower quorum. So
/// the registration comes first and the power second, in both directions.
pub const ET_VAL_NO_CONSENSUS_KEY: Code = "ET-VAL-004";
/// A consensus key already registered by another member, or one that is
/// somebody's MEMBER key. Both would make one key two identities, and the
/// second would put an economic signature back on a validator host — which is
/// the separation this key exists for.
pub const ET_VAL_KEY_IN_USE: Code = "ET-VAL-005";

// Governance
pub const ET_GOV_NOT_ESTABLISHED: Code = "ET-GOV-001";
pub const ET_GOV_OUT_OF_RANGE: Code = "ET-GOV-003";
pub const ET_GOV_COOLDOWN: Code = "ET-GOV-004";
pub const ET_GOV_UNKNOWN_PROPOSAL: Code = "ET-GOV-005";
/// A re-denomination the ledger cannot carry: a factor outside the governed
/// band, a unit that would round to nothing under it, or a debtor's book that
/// scaled by it would no longer count in the `u64` the cached debt is
/// (`State::book_survives`). Asked at the proposal and at the enacting assent.
pub const ET_GOV_BAND: Code = "ET-GOV-006";
/// An assent from outside the electorate: the member holds no external seed,
/// so their weight under that measure is exactly zero.
///
/// **Refused rather than silently discounted**, which is the same rule
/// `ET-SED-002` already follows: a recorded assent that did not count would be
/// a vote the ledger shows and does not use, and ledger state carries what
/// must be enforced rather than what a member prefers. A member who is later
/// endorsed re-assents, which is a fresh decision rather than a formality —
/// the same reasoning §Governance gives for having no vesting.
///
/// Numbered 007 rather than reusing the retired 002: an old client that still
/// maps 002 to "unknown parameter" would translate this into something false.
pub const ET_GOV_NO_MANDATE: Code = "ET-GOV-007";
/// An assent from a member already on the proposal's record. Refused rather
/// than absorbed: the assent set took the duplicate silently, so a re-assent
/// was admitted without limit, free, and a durable replay id each time. A
/// zero-priced transition must destroy its own precondition, and this is what
/// refuses the second call.
pub const ET_GOV_ALREADY_ASSENTED: Code = "ET-GOV-008";
/// A withdrawal by somebody other than the proposal's author: a proposal is
/// the author's own word, so nobody else may take it back.
pub const ET_GOV_NOT_AUTHOR: Code = "ET-GOV-009";
/// A `StakeDecay` that moves the ratio in force by more than
/// `STAKE_DECAY_STEP` per thousand in one enactment. Decay drops an edge it
/// takes to nothing, so a ratio moved too far erases standing faster than the
/// cooldown lets the next vote move it back; one step at a time keeps every
/// value it passes through undoable. Asked at the proposal and at the
/// enacting assent, against the ratio in force at each.
pub const ET_GOV_STEP: Code = "ET-GOV-010";
// ET-GOV-011 (a governed price on cover moved past its step) is retired with
// the dial and not reused: the ledger prices no cover, so nothing is left for
// it to refuse, and a stale client mapping it should find nothing rather
// than another refusal.
/// A `CoverHorizon`, a `BondFraction`, a `SeatFraction` or a `StakeFraction`
/// outside a factor of
/// `k::DIAL_STEP_FACTOR` of the value in force, or a `FadeTerms` more than
/// `k::FADE_TERMS_STEP` from it, in one enactment. Each of them reaches every
/// member from the block that enacts it — the horizon every purchase's cover,
/// the bond every write, the seat unit every row a sponsor can bring in, the
/// window every listing's next part — and the cooldown keeps the vote moving
/// it back closed for a season, so a dial moves one step an enactment and
/// every value it passes through is one the next vote can undo. Asked at the
/// proposal and at the enacting assent, against the value in force at each.
pub const ET_GOV_DIAL_STEP: Code = "ET-GOV-012";

// Operation bonds (enforced in `apply` after the envelope checks and before
// dispatch — see `bond_gate`).
/// The submitter's remaining headroom cannot cover this transition's bond.
/// This is the "network denies to execute" point, and it is deliberately the
/// SAME ceiling that already refuses debt beyond capacity rather than a
/// second, independent limit.
pub const ET_BOND_EXHAUSTED: Code = "ET-BND-001";
/// A `ForfeitBonds` crank against a member that is not in sustained
/// exhaustion, or that holds nothing to forfeit. A pure state check, exactly
/// like `MarkExpired`: the sanction cannot be forged against a member who
/// never saturated the gate. ONE code for both, because the crank is
/// permissionless and its refusal is an answer to whoever sent it: two codes
/// told a stranger whether a member was saturated and whether it held bonds,
/// two facts the views serve only to the member and to validators.
pub const ET_BOND_NOT_FORFEITABLE: Code = "ET-BND-002";
/// A priced transition with no signer that resolves to a member, so there is
/// nobody to charge. Refused rather than waved through, because a
/// trade may name a party by KEY: without this, two fresh keys signing a
/// `Sale` between themselves would write two account rows and a contract for
/// nothing, which is the free channel deleting `OpenAccount` exists to close.
///
/// The honest reading for a client is "you have nobody to trade with yet" —
/// the newcomer's first transaction is carried by the established member who
/// chose to trade with them, exactly as `bonded_party` describes.
pub const ET_BOND_NO_PAYER: Code = "ET-BND-004";
/// The payer's own write budget is zero because their STATUS zeroed it, not
/// because they spent it. `bond_headroom` returns 0.00 for any member that is
/// not `Active`, so without a code of its own every priced transition a
/// suspended member signs for themselves arrives as `ET-BND-001` — which tells
/// them to wait for bonds to release, and no bond was ever charged, so waiting
/// is not the remedy. Worse, `ET-BND-001` arms the saturation counter and the
/// epoch sweep forfeits on it: a suspended member holding 20.00 encumbered from
/// before the suspension loses all of it, permanently, for nothing but trying
/// to use their own wallet.
///
/// The honest reading for a client is "your status has suspended your write
/// budget": what a non-Active member may still do — be paid, repay an IOU,
/// register guardians, rotate, exit — a co-signer with
/// headroom can pay for, because the bill goes to the first signer in
/// canonical order who CAN pay and a suspended member never can.
pub const ET_BOND_STATUS: Code = "ET-BND-005";
/// The sponsor's SEAT REACH is spent: no seat unit of the seed's flow reaches
/// them on the write layer once every live seat is netted out, so this trade
/// cannot bring a new row into the ledger.
///
/// Distinct from `ET-BND-001` on both counts that matter. The remedy is
/// different — a work bond releases on schedule and nothing releases a seat,
/// so only new backing reaching the sponsor opens one — and it **must not arm
/// the saturation counter**: a seat refusal is a member having brought in as
/// many people as their standing carries, and arming forfeiture on it would
/// let the epoch sweep take a member's bonds for exactly that.
///
/// The honest reading for a client is "you have brought in as many people as
/// your standing carries; more backing on you opens more".
pub const ET_BOND_SEAT_UNBACKED: Code = "ET-BND-006";

// Transaction envelope (replay/expiry/window — enforced in `apply`
// before dispatch, ahead of every other check).
pub const ET_TX_REPLAY: Code = "ET-TX-001";
pub const ET_TX_EXPIRED: Code = "ET-TX-002";
pub const ET_TX_WINDOW_TOO_LONG: Code = "ET-TX-003";
/// The caller (`Replica::apply_block_to`) could not compute this
/// transaction's id (`SignedTx::id`) at all — a defensive code path, since
/// `codec`-encoding a plain in-memory struct into a `Vec` cannot fail in
/// practice; recorded as an ordinary failed outcome rather than silently
/// dropping the transaction (see that function's doc comment).
pub const ET_TX_UNDIGESTABLE: Code = "ET-TX-004";

// Corridors (`corridor`). Evidence is a partner validator's signed answer;
// whether it verifies is a pure rule over the set the opening vote recorded.
/// The corridor named is not on this ledger, or is not open for the
/// transition (a send and a mirror, a refusal, need it open).
pub const ET_COR_NOT_OPEN: Code = "ET-COR-001";
/// A send the sender's own money does not fund: its balance, the IOUs the
/// corridor row owes it and the cover its standing carries at the term named
/// are short of the amount, and a corridor send is never an IOU the row
/// holds. Refused whole.
pub const ET_COR_UNFUNDED: Code = "ET-COR-002";
/// A mirror or a forward of a number the corridor cannot take: below its
/// watermark, handled already (mirrored, forwarded, or refused ahead of the
/// watermark), or past the window (`k::CORRIDOR_WINDOW`); a refusal whose
/// page names no such number whose refusal is due; or a settlement whose
/// page names no send in flight that the partner handled. Each number is
/// handled once, inside the window, and a page crank does something or is
/// refused.
pub const ET_COR_ORDER: Code = "ET-COR-003";
/// The evidence does not verify: a wrong path (for a mirror or a refusal, one
/// that is no page of this chain's line covering the number), an attesting
/// key outside the partner's recorded set or named twice, a signature that
/// does not check, or attesting power that is not above the third (the two
/// thirds for a new set) of the recorded set's.
pub const ET_COR_EVIDENCE: Code = "ET-COR-004";
/// The evidence verifies but does not say what the transition claims: a body
/// that is not the shape served, another chain, a page with no row for the
/// number, another beneficiary, a status the transition does not act on.
pub const ET_COR_CLAIM: Code = "ET-COR-005";
/// A refusal inside the wait: every number its page could refuse is younger
/// than `k::CORRIDOR_WAIT_DAYS` calendar days, counted from the later of the
/// send's day and the day its number entered the window, in which its
/// recipient may still mirror it, or a hub still forward it.
pub const ET_COR_WAIT: Code = "ET-COR-006";
/// A corridor row may not do that: exit, declare a seed, register guardians or
/// rotate keys, register a consensus key or hold voting power, be suspended.
/// Nobody signs for it; the chain's certificate is its authority.
pub const ET_COR_ROW: Code = "ET-COR-007";
/// Opening or repointing refused: a corridor to that partner is there already
/// (a repointing to the id it already has is the one exception: it re-anchors),
/// the partner is this chain, the recorded set is empty, names a key twice
/// or carries no power, the partner's unit is under one minor unit, or a
/// repointing's unit would divide the rate to nothing or past a `u64`.
pub const ET_COR_OPEN: Code = "ET-COR-008";
/// Closing refused: the row holds a bond. A send still in flight does not
/// refuse it (it is lost), nor does a negative debt (it is swept to the
/// reserve) or a debt (it stays, falls due at the close and defaults at the
/// next boundary).
pub const ET_COR_CLOSE: Code = "ET-COR-009";
/// A set update whose smallest attested height is not newer than the recorded
/// set's height, whose new set is empty, has no power, names a key twice or is
/// longer than a recorded set may be, or is a CHANGED set the recorded
/// validators who attested it do not vouch for: they must hold more than a
/// third of the new set's power. The set already recorded, read again at a
/// higher height, is not refused: it confirms the record.
pub const ET_COR_SET: Code = "ET-COR-010";
/// A mirror that would seat a new key is for less than the seat unit: a first
/// payment to a new key is at least the seat unit.
pub const ET_COR_SEAT: Code = "ET-COR-011";
/// A corridor send refused because its sender already has `k::MAX_STALE_SENDS`
/// STALE payments waiting on that corridor (in flight for more than
/// `k::STALE_SEND_DAYS` calendar days: the silent beneficiaries), or a
/// forward because the inbound row already has `k::MAX_STALE_FORWARDS` stale
/// forwards waiting on the outbound corridor: a payment nobody can mirror
/// holds a place in the partner's window for the wait, so what one sender
/// may leave there is bounded, while a fresh send is bounded by its funding
/// alone.
pub const ET_COR_BUSY: Code = "ET-COR-012";
/// A partner unit update that is not newer or changes nothing: its smallest
/// attested height is not past the height the unit was read at, the unit is
/// under one minor unit or the one recorded, or the rate it would leave is
/// nothing or past a `u64`. Nothing changes.
pub const ET_COR_UNIT: Code = "ET-COR-013";
/// A mirror signed at a rate that is not the corridor's rate in force: the
/// rate moved since the seller signed (a rate vote enacted, a partner unit
/// followed, a re-denomination), and a mirror pays only the figure its seller
/// consented to. Nothing is written; the seller signs again at the new rate.
pub const ET_COR_RATE: Code = "ET-COR-014";
/// A forward to a chain this ledger does not forward to: the route's next
/// chain has no open corridor here, or that corridor's forwarding dial is
/// off (`Corridor.forwarding`). The send is refused after its wait, as any
/// send nobody here can carry, and the sender's ledger refunds it.
pub const ET_COR_NO_FORWARD: Code = "ET-COR-015";
/// A route that cannot stand: more than `k::MAX_ROUTE_HOPS` chains, a chain
/// id that is not path-safe or too long, a chain named twice, or one naming
/// this chain or the corridor's partner. Refused where the send is made, and
/// at a hub for the rest of the route, at once.
pub const ET_COR_ROUTE: Code = "ET-COR-016";
/// Evidence read against a recorded partner set older than its trusting
/// period: the set was recorded, or last read again, more than
/// `k::CORRIDOR_TRUST_EPOCHS` epochs ago, so a mirror, a forward, a refusal, a
/// settlement or a unit update refuses whatever the keys attested. The same
/// set read again at a higher partner height (`CorridorSetUpdate`) mends it,
/// and a repointing where more than two thirds of the recorded keys cannot
/// attest.
pub const ET_COR_STALE_SET: Code = "ET-COR-017";
