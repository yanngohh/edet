/**
 * The read views the node serves, as the client types them. `scripts/view-shape.py` gates every
 * interface declared here against what the node emits.
 */

import type { InclusionProof } from "../proof";
import type { Key, Party } from "./party";

// ---------------------------------------------------------------- views ----

/**
 * What `/network` serves. **Every field here must exist in
 * `crates/node/src/serve/views/mod.rs::network`** — nothing in the type system
 * gates that, and it has cost twice: six admission fields the
 * node had never served (one of which silently disabled onboarding), and the
 * paper pass found `phi`, `gauge_g` and `kappa_vol` here, two of them RENDERED
 * as stat cards. `gauge_g` names a macroprudential governor, and
 * the paper and the paper both say there is no such brake in this design —
 * so the client was showing `NaN%` under help text promising the community
 * throttles credit centrally. **A view that describes a mechanism the chain
 * does not run is read as a promise.** `serve/tests.rs` gates the shape at the
 * wire now.
 */
export interface NetworkView {
    index: number;
    n: number;
    height: number;
    /** **The height of the last block that wrote what a read serves** (one
     *  carrying a transaction, or closing an epoch), the head where the node
     *  opened its store: `height` moves with every empty block, this only
     *  where `/members`, `/contracts`, `/proposals`, `/params` and a member's
     *  detail can have changed. The node's word (`node.ts::pollActive` reads
     *  everything again at least every `READ_CEILING_MS`); absent from a node
     *  that does not serve it, which is read as moving at every poll. */
    moved_at?: number;
    /** **The lowest height the node still holds**, what it serves a syncing
     *  peer from: a node below the floor of every node it could sync from
     *  cannot take the blocks it missed (`nodeHost.ts::behindBy`). Absent
     *  from a node that does not serve it, which says nothing either way. */
    history_floor?: number;
    /** Every signed envelope is bound to this — see `lib/txdigest.ts`. */
    chain_id: string;
    /** **The protocol stamp the node speaks** (`codec::PROTOCOL_VERSION`): the
     *  shape of the state and of what crosses a corridor. Shown beside the
     *  app's own version in the drawer, confirmed like any figure
     *  (`components/ProtocolStamp.svelte`). */
    protocol: number;
    /** The set signing the next height: each validator's consensus key and
     *  power, which `lib/vouch.ts` counts signed answers with. */
    validator_set: { key: string; power: number }[];
    /** The node's fingerprint of that set. Never read by the wallet, which
     *  recomputes it (`attest.ts::setFingerprint`); shown for an operator. */
    validator_set_fingerprint: string;
    epoch: number;
    mempool: number;
    members: number;
    active_members: number;
    epoch_secs: number;
    /** Calendar day N begins `N × epoch_secs + epoch_offset_secs` (`kernel::constants::epoch_at`). */
    epoch_offset_secs: number;
    /**
     * **The days the chain did not run** (`State::pauses`): one entry per
     * halt, `from_epoch` the first ledger epoch after it and `days` the days
     * the chain did not run IN ALL from genesis to it, CUMULATIVE, this halt's
     * and every earlier one's. Ledger epoch `e` falls on calendar day `e`
     * plus the `days` of the last entry at or before it (`lib/epoch.ts`).
     * Empty on a chain that never halted.
     */
    pauses: { from_epoch: number; days: number }[];
    min_maturity_epochs: number;
    /** How far past its acceptance a claim may mature and still be covered
     *  (`ParamKey::CoverHorizon`). A longer maturity books uncovered however
     *  much capacity carries it, so the trade page reads it beside the
     *  debtor's capacity. */
    cover_horizon_epochs: number;
    /** The chain's term, genesis data, the unit `fade_epochs` is governed in. */
    lapse_epochs: number;
    /** How far ahead a part of negative debt created now is stamped
     *  (`Params::fade_epochs`, `ParamKey::FadeTerms` terms): its `gone_epoch`,
     *  the day a listing runs it down to, so a vote moves new parts only
     *  (`lib/lapse.ts`). */
    fade_epochs: number;
    /** A supporter's own debts falling due within this many epochs are paid
     *  from what its sales bring in before any share reaches a beneficiary: a
     *  third of the chain's term (`Params::direct_after_own_epochs`). */
    direct_after_own_epochs: number;
    theta_adopt: number;
    dust: number;
    v_base: number;
    /** How many members hold a seed. */
    seed_members: number;
    /** **The ledger's record, as counts.** Contracts settled or cured (within
     *  the retention window closed rows are kept for), how many of those were
     *  cured — paid in full after they fell due unpaid — and contracts open;
     *  beside them the MEMBERS in default (their open default above dust), since
     *  one default is several rows. A member's share of a default (a leg) is no
     *  contract and is counted in none of them. Community-wide and nameless:
     *  what a member weighs when deciding how far to trust a ledger, not who
     *  owes whom. */
    contracts_paid: number;
    contracts_cured: number;
    members_in_default: number;
    contracts_open: number;
    /** What is real: the flow actually drawn through the seed members, less
     *  what paid legs have lifted from them — the covered credit the seed
     *  stands behind. A defaulted piece whose leg is paid keeps its hold, and
     *  that hold is no credit the community covers. */
    covered_credit: number;
    /**
     * The community's seed, all of it seated by a ceremony — genesis
     * or an endorsed amendment.
     *
     * There was a `declared_seed` beside this, carrying an UPPER BOUND
     * rather than a measure: a member whose own capacity came from inside
     * could declare against it, so the declared total inflated geometrically
     * — seed 100, twelve joiners, 204,900 — while what those twelve could owe
     * together stayed at 100. That declaration is refused at the ledger now,
     * so there is one figure and this is it.
     */
    external_seed: number;
    /**
     * **The roll the vote is counted in** (`State::live_external_minor`):
     * each seed member's declaration less the lent part of its own legs left
     * unpaid three terms past their dates. What an assent weighs; cover and
     * the seats read `external_seed`. Bucketed like `covered_credit` on a
     * sealed chain, never above `external_seed`. Optional for a node that
     * does not serve it.
     */
    live_external_seed?: number;
    /** What one more epoch of amendments may still admit (§Governance). */
    seed_headroom: number;
    /** Pinned at 1.0 means the ceiling binds and credit is rationed
     *  first-come-first-served. It is NOT a throttle anybody operates. */
    utilisation: number;
    /** Live obligations that fell to the uncovered tier — the figure that tells
     *  a seed member their seed is small, where utilisation only says it is
     *  full. */
    uncovered_obligations: number;
    validators: number[];
    peers: string[];
    /** **Peers the firewall let through to the consensus port**, neither a
     *  validator the ledger names nor a configured peer
     *  (`engine_halt::unlisted_peers`). Served to a validator alone. */
    unlisted_peers?: number;
    state_hash: string;
}

/** Mirrors `crates/state/src/types.rs::MemberStatus`. There is no admission
 *  ladder: `active` is the resting state of every account that exists, and the
 *  other two are a governance sanction and a voluntary departure. */
export type MemberStatus = 'active' | 'suspended' | 'exited';
export type ContractStatus = 'active' | 'settled' | 'expired' | 'cured';

/**
 * **Whom a row is owed to** (`crates/state/src/types.rs::Owed`), which decides
 * where a payment on it goes:
 *
 *   - `purchase`: its covered part is owed to the COMMUNITY (the seller was
 *     paid at once, in a balance the purchase created) and its uncovered part
 *     to the seller, as an IOU the seller holds on the buyer;
 *   - `creditor`: the whole row to its creditor — an IOU, an award, a seed
 *     member's subrogated claim, a creditor's remnant after a default;
 *   - `community`: the row to the community — a seed member's share of a
 *     default it stepped in for, owed by the seed member itself; past its date
 *     the levy lends it a slice each day over the term after it, and what it
 *     has lent (`ContractView.lent`, the row's `creditor_part`) is owed back
 *     to the members it took from;
 *   - `paid`: nothing — the record of a purchase paid in full from the buyer's
 *     balance, closed as it was written;
 *   - `levy`: a seed member's own leg the levy has lent all of, a slice each
 *     day over the term after its date, from the reserve, then from seed
 *     members' balances, then from the parts of every balance past their
 *     stamp, then from every balance in proportion to what it holds, now
 *     owed back to them. Still the seed member's debt
 *     and a default on its record, so it names its own debtor where a
 *     creditor would stand, as the leg did; what its sales pay on it, and
 *     what its defaulter pays on the piece it holds, go into the reserve and
 *     back to the members by tally (`MemberDetail.levied`).
 *
 * Not an amount, so served to every reader like the status.
 */
export type ContractOwed = 'purchase' | 'creditor' | 'community' | 'paid' | 'levy';

/**
 * Authenticated reads (the paper's §Implementation):
 * the node now serves these reputation/risk fields only to an
 * AUTHENTICATED viewer (any member, not just a party — pricing a stranger's
 * risk before transacting is the whole point of exposing them) and omits
 * them entirely — key absent, never zeroed — for an anonymous read. They
 * are `?:` here for exactly that reason: a read with no credential (before
 * the vault opens, or before the chain is confirmed) must read as "unknown",
 * not as a zero score.
 * Every consumer (lib/risk.ts, lib/autosign.ts, community UI) must treat
 * `undefined` as "hold"/"don't know", never as "safe".
 */
export interface MemberSummary {
    id: number;
    /** Wallet-like hex handle (0x + 40 hex chars), **fixed when the row was
     *  seated** (`Member.address`): derived from this chain's id and the key
     *  the account was seated with (`invite.ts::addressOfKey`), and never
     *  changed, so a guardian rotation keeps it and the same key seated on
     *  another ledger is another account there.
     *  **`null` for a corridor row**, which holds no key: it is named by its
     *  `corridor` field instead (`disclose::address_value`). */
    address: string | null;
    /** Current Ed25519 public keys (hex). **Absent for a caller with no
     *  member credential** — a key that has not traded yet has no member row, so its
     *  wallet reads the list anonymously and the node publishes only
     *  id/address/status (`disclose::member_row_with`). */
    keys?: string[];
    /** **The keys a guardian rotation took this account off** (hex), oldest
     *  first, served beside `keys` and absent where they are: each still NAMES
     *  the account (a payment to one reaches it) and none signs. The first is
     *  the key the account was seated with, which its address derives from. */
    retired_keys?: string[];
    status: MemberStatus;
    /** **The partner chain this row is the corridor to**, `null` for every
     *  other row (`Member.corridor`). A corridor row is served exact to every
     *  caller and is a community's position toward another community, never a
     *  person: it is labelled "Corridor to <partner>" wherever a member is
     *  named. Absent from a node that predates corridors. */
    corridor?: string | null;
    /** What the community will carry this account for: the cut into it. Zero
     *  for an account nobody has staked on, by arithmetic rather than by rule.
     *
     *  **Optional, and absent is not zero.** A cut is a max-flow, so the list
     *  view answers a bounded number of them per read and omits the rest —
     *  and it answers none at all to an unauthenticated caller. Every reader
     *  here already treats a missing risk input as unknown and holds
     *  (`lib/risk.ts`, `lib/autosign.ts`); a zero would read as "nobody backs
     *  them", which is a different and actionable claim. */
    capacity?: number;
    /** **What the community stands behind this member altogether**: the
     *  capacity they can still draw PLUS the covered credit they carry that the
     *  seed still stands behind (`State::backing`): a defaulted piece whose leg
     *  is paid is not. `capacity` has that covered debt taken off already,
     *  so a comparison of debt against capacity counts the debt twice; the
     *  advisory score reads THIS (`lib/risk.ts`).
     *
     *  Absent exactly when `capacity` is, and sealed like it: pow2-rounded UP
     *  for a viewer who is neither the member nor a validator while
     *  `SealAmounts` is on (`lib/display.ts::othersRounded`). */
    backing?: number;
    debt: number;
    /** **The positive balance**, sealed like `debt`: pow2-rounded UP for a
     *  viewer who is neither the member nor a validator while `SealAmounts` is
     *  on. What a seller reads to say how much of a purchase the buyer's
     *  balance pays (`lib/trade.ts::paymentLine`, which treats a rounded one
     *  as a bound). */
    balance: number;
    /** What this member may confer on somebody else: their declared seed if
     *  they are a seed member, otherwise their own capacity. A DIFFERENT quantity
     *  from `capacity` — that is how much the community will carry you, this
     *  is how much you may carry others — and the two must not be conflated. */
    conferrable?: number;
    /** Declared seed, present only for a seed member — and a SCALAR here,
     *  because a list row carries the headline figure only. `MemberDetail`
     *  narrows it to the three-part object the detail view serves. */
    seed?: number;
    /** Defaulted and not yet cured, in MAJOR units like every other amount on
     *  this row (and like `NetworkView.dust`, which is what it is compared
     *  against). Sealed like `debt`. */
    open_default?: number;
    /** Who has put standing behind this account, and how much. Served to
     *  every member — a stake is a creditor's recorded placement, and the
     *  model rests on standing being legible to the members — and never to an
     *  anonymous read, where it is absent: not known for this read, never
     *  "nobody". */
    backers?: { member: number; amount: number }[];
    /** Advisory-risk inputs (see lib/risk.ts). `backing` and `debt` above
     *  carry the rest: the score is built on the quantities the cut produces,
     *  so there is no trust mass and no governor brake, and no field here
     *  declares one — `just view-shape-check` holds this type to what the
     *  node serves. Sealed for a non-party like the amounts above. */
    d_in?: number;
    d_out?: number;
    /** **Who stands behind this account's first purchase**, while the window
     *  its seating opened stands (`StoodView`): a newcomer seated by SELLING
     *  to a member. `null` once its first purchase has booked, the window has
     *  passed, or for an account seated otherwise; absent to an
     *  unauthenticated caller. */
    stood?: StoodView | null;
}

/**
 * **A newcomer's first purchase, stood behind by the member that bought from
 * it** (`Seat.stood`): from anybody, until `until`, up to `up_to`, where the
 * newcomer has no cover of its own and the member is active, covered on the
 * member's standing as an invitation is on the inviter's.
 */
export interface StoodView {
    /** The member that bought from the newcomer and stands behind it. */
    by: number;
    /** The last epoch of the window. */
    until: number;
    /** The most the guarantee covers: what the member paid for the seating.
     *  Sealed like the balance: exact to the newcomer, the member named and a
     *  validator, rounded up for anybody else. */
    up_to: number;
}

export interface ArbTermsView {
    arbiters: number[];
    quorum: number;
    window_epochs: number;
    award_cap: number;
}

/**
 * Authenticated reads: `debtor`/`creditor` (the graph edge) and the
 * arbitration-tribunal fields are exact only for a party, a named arbiter,
 * or a validator — ABSENT (not zeroed/pseudonymized) otherwise, so a
 * non-party's read is `{ id, outstanding, original, status, ... }` with no
 * counterparty identity at all. Every UI list that iterates `/contracts`
 * unfiltered (as opposed to a `myMember.owes`/`owed` list, always
 * self-party) must filter defensively rather than assume these are set.
 */
export interface ContractView {
    id: number;
    debtor?: number;
    creditor?: number;
    /** The member that invited the debtor and stands behind this, its first
     *  purchase, or null: the inviter holds the loss if the debtor does not
     *  pay. Served to the parties only, like `debtor`. */
    guarantor?: number | null;
    outstanding: number;
    original: number;
    status: ContractStatus;
    maturity_epoch: number;
    created_epoch: number;
    /** The epoch the claim was accepted — the base its cover horizon is
     *  measured from, which a subrogated piece inherits where
     *  `created_epoch` restarts. */
    accepted_epoch: number;
    /** Whom the row is owed to (`ContractOwed`). */
    owed: ContractOwed;
    /**
     * **What any balance the debtor receives pays down first**: the covered
     * part of a purchase, what of a seed member's leg the levy has not lent,
     * nothing of a row owed to its creditor. Owed to the community, so whoever the debtor sells
     * to pays it — nobody holds it, and nobody has to buy anything back.
     *
     * An amount, sealed on exactly the same access as `outstanding`.
     */
    community_part: number;
    /**
     * **What is owed to the creditor**: the rest of `outstanding`. An IOU,
     * paid from the debtor's later receipts — the rows due earliest first, and
     * within a row after its `community_part` — or netted when its holder
     * buys from the debtor. It is not a balance anybody spends: only a balance pays a debt.
     * On a leg — a seed member's own row — it is what the levy has lent of
     * it (`lent`), owed back to the members the reserve and the levy lent from, paid by the seed member's
     * receipts first and netted by nobody, since nobody holds it. Sealed like
     * `outstanding`.
     */
    creditor_part: number;
    /**
     * **What its creditor may take in kind**, two signatures and no delivery:
     * the creditor part, less the leg a seed member still owes the community
     * for this very piece. A purchase from the debtor nets this much of the
     * row (`repay.ts::nettable`); the rest is paid by what the debtor sells.
     * Sealed like `outstanding`.
     */
    in_kind: number;
    /**
     * Whether the community stands behind any of this obligation, or the
     * creditor carries all of it alone (§Recourse). True when some part is
     * covered — which may be less than the whole: `uncovered` says how much
     * is not.
     *
     * The single most decision-relevant fact about a claim, and it is not
     * inferable from anything else on this record: a covered obligation
     * reserved flow at acceptance and the recourse machinery is behind its
     * covered part; an uncovered one reserves nothing, triggers no community
     * recourse on default, and is the creditor's own risk. Both are ordinary
     * and both are consented to — the uncovered tier is not a fallback but the
     * operating mode of a young community.
     */
    covered: boolean;
    /**
     * **The part of `outstanding` at the creditor's own risk.** A claim is
     * covered as far as the debtor's capacity reached when it was booked and
     * uncovered above it, in one row, so `outstanding − uncovered` is what the
     * community's seed stands behind. Equal to `outstanding` when `covered` is
     * false, zero when the whole of it is covered.
     *
     * A receipt of the debtor's pays the COVERED part first — the seed is
     * the fallback for a debtor who does not pay, so a payment releases it
     * first — and reaches this part after it; only the creditor buying from
     * the debtor nets this part directly. At default only what is still
     * covered moves to the seed members, and this remnant stays the
     * creditor's IOU on the defaulter.
     *
     * An amount, so sealed on exactly the same access as `outstanding`: exact
     * for a party and a validator, pow2-rounded UP for anybody else while
     * `SealAmounts` is on — and the two rounded independently, so their
     * difference is no figure at all.
     */
    uncovered: number;
    /**
     * **What of a leg the levy has lent** (`Contract.lent`), a slice at each
     * boundary of the term after its date: owed back to the members it took
     * from (`creditor_part`), the rest still owed to the community
     * (`community_part`); all of it on a `levy` row, zero on every row that is
     * no leg past its date. Sealed like `outstanding`; optional for a node
     * that does not serve it.
     */
    lent?: number;
    arb?: ArbTermsView | null;
    arb_attested?: number[];
    arb_awarded?: boolean;
    /** What the panel awarded the buyer once its window closed: paid from the
     *  seller's balance first and owed as an IOU for the rest, so the part
     *  paid leaves no row of its own and this is where the parties read it.
     *  Zero until then, and zero if the quorum was not reached. */
    arb_award?: number;
}

/**
 * **One direction of a support listing**: a member, and the SHARE — a
 * fraction in (0, 1] — of what the supporter's sales bring in that goes to
 * them, once the supporter's own debts falling due within
 * `NetworkView.direct_after_own_epochs` are paid. The listing is the
 * supporter's alone: being paid cannot hurt anybody, so nobody approves it.
 */
export interface SupportEdgeView {
    member: number;
    share: number;
}

/**
 * **One part of a balance** (`Member.pos_parts`): a part carries an epoch
 * stamped when it was created, wherever it is spent. It keeps its value: a
 * covered default's legs left unpaid past their dates are lent a slice each
 * day over the term after, by the reserve, then by seed members' balances,
 * then by the parts of every balance past their stamp, then by every balance
 * in proportion to what it holds that day (`sale::levy_legs`);
 * and a holder's listing runs its parts down into the beneficiaries' debts
 * to the community by their stamps (`lib/lapse.ts`). Served beside exact
 * amounts only — a part's size is the disclosure — so to the member and a
 * validator.
 */
export interface BalancePartView {
    /** What the part holds now. */
    amount: number;
    /** Its stamp: the first epoch a listing has run it down to nothing, the
     *  order a listing offers parts in, and the epoch from which the levy
     *  takes the part before it takes any balance in proportion. */
    gone_epoch: number;
}

export interface GuardianView {
    guardians: number[];
    threshold: number;
    veto_window_epochs: number;
}

/**
 * Authenticated reads: relationship fields (sponsors, guardian,
 * pending_rotation, bonds, the waterfall graph) are exact only for the
 * member themself, a named sponsor/
 * guardian, or a validator — ABSENT otherwise (whole-field-family gate, all
 * or nothing per family; see `crates/node/src/serve/views/members.rs::member`'s doc
 * comment). `sigma_w` etc inherit `MemberSummary`'s `?:` treatment. `owes`/
 * `owed` are always arrays (never absent), but their `ContractView` entries
 * individually drop `debtor`/`creditor`/`arb*` per the same rule when this
 * viewer isn't a qualifying party to THAT contract (relevant mainly to a
 * validator or named-arbiter viewer browsing someone else's book; a self
 * read always qualifies for its own contracts).
 */
/**
 * Operation-bond position: what this member has reserved against its own
 * write ceiling right now. Optional for the same reason the stake families
 * are — it rides the `full_access` gate, so it is ABSENT unless the viewer is
 * the member themself or a validator.
 *
 * `encumbered` is reserved, never spent: it returns to `headroom` on its own
 * schedule and is paid to nobody, so this is not a fee balance and must not
 * be presented as one. `free_remaining` is the allowance left this epoch,
 * which is what ordinary use actually runs on — a member only ever touches
 * `headroom` after exhausting it.
 */
/** The seed member side of a member's own detail view. */
export interface SeedMemberView {
    /** What they have undertaken to stand behind — and, since every
     *  declaration is ceremony-seated, the share of the community's external
     *  seed that is theirs. It is what governance weighs, so a member with
     *  `declared === 0` may propose and may not assent. */
    declared: number;
    /** What is drawn through them right now — the floor a withdrawal may not
     *  go below, since the debt did not shrink because they changed their
     *  mind. */
    committed: number;
    /** **The seed it votes with** (`State::live_seed_minor`): `declared`, less
     *  what the levy lent of its own legs and it has left unpaid three terms
     *  past their dates. Sealed like `committed`, never above `declared`;
     *  optional for a node that does not serve it. */
    live?: number;
    /** **The last epoch it votes in unless it signs** (`State::vote_lapses_at`):
     *  its last applied signature plus twelve of the chain's terms
     *  (`FRANCHISE_SILENCE_TERMS`); from the next epoch `live` is nothing until
     *  it signs again, an assent included. Served to the member and a
     *  validator only, absent otherwise, and absent while the member is
     *  suspended: the clock does not run under a sanction. */
    vote_lapses_at?: number;
}

/**
 * **What a member sold** (`State::sold_minor`, a tally no rule reads): what
 * its buyers paid it, by term. Sealed like the balance: exact to the member
 * and a validator, the power-of-two bucket to anybody else.
 */
export interface SoldView {
    /** The last term's, or null until the chain has run a term whole. */
    last_term: number | null;
    /** This term's so far. */
    this_term: number;
}

export interface OperationBondView {
    encumbered: number;
    /** What the write gate may still encumber: what the seed reaches this
     *  member for plus the negative debt it holds, less what it owes and has
     *  encumbered (`State::bond_headroom_minor`). */
    headroom: number;
    /** The bond unit, `BondFraction × v_base`: what one bonded write reserves.
     *  It prices writes and nothing else. */
    unit: number;
    /** The seat unit, `SeatFraction × v_base` (`State::seat_price_minor`):
     *  what seating one row holds of `seat_reach`, a dial apart from the bond.
     *  Optional for a node that predates the separation, where a seat cost a
     *  bond unit. */
    seat_unit?: number;
    free_remaining: number;
    saturated_epochs: number;
    /** **What this member's standing still carries in NEW ROWS**, in
     *  denomination units: divided by `seat_unit`, how many more newcomers
     *  they can bring into the ledger (`lib/seats.ts`). A bond is a rate and
     *  refills every epoch; a row is a stock, so seating one holds a seat unit
     *  of this for as long as the row exists and nothing gives it back. It
     *  falls only when a row is seated and rises only when new backing reaches
     *  the member: the seed's reach alone, since a balance seats nobody. */
    seat_reach: number;
    /** **Has this account something to lose?** — the gate's own qualification
     *  for the free allowance, served rather than re-derived: the seed's reach,
     *  or the negative debt it holds, at the establishment floor.
     *  Computing it in the client as `conferrable > dust` matches what the
     *  gate did when that line was written; the gate reads the same quantity
     *  GROSS of live credit now, so the two would have disagreed exactly when a
     *  member's backers were busy — the case where being told "nobody is
     *  backing you" is worst. */
    established: boolean;
    /** **May this member put a proposal on the record?** The floor
     *  `apply::propose` reads (`bond::has_something_to_lose`): `established`
     *  without the status, so a suspended seed member may propose its own
     *  reinstatement. A seed amendment is exempt from it at the ledger.
     *  Optional for a node that does not serve it. */
    may_propose?: boolean;
    /** **The one self-act the seat paid for**, while it is unspent: a newly
     *  seated row may register guardians once on its own key, without a
     *  co-signer, and the gate spends it whether or not the write is
     *  accepted. */
    seat_slot: boolean;
    /** **Newcomers this member can seat on the reach of members who OWE it**,
     *  beside the ones `seat_reach` carries. A member who only sells has no
     *  reach, so a trade seating a newcomer beside them is held on one of
     *  their buyers, at most one live seat per buyer; each buyer is asked
     *  alone, and the ledger decides each trade. A count of rows. */
    seats_drawable: number;
    /** Rows sellers this member owes have seated on its reach. */
    seats_drawn_on_you: number;
}

/**
 * What a member's own detail view serves. **`seed` is narrowed here**, and
 * the reason is the defect that found it: `MemberSummary` types it as the
 * scalar a list row carries, `MemberDetail` inherited that, and the detail view
 * has always served an object. So the field the governance electorate is read
 * from was both unreachable and mistyped, and the Assent button was offered to
 * everybody because nothing could ask the question. `just view-shape-check`
 * compares types as well as names since.
 */
export interface MemberDetail extends Omit<MemberSummary, 'seed'> {
    seed?: SeedMemberView;
    // `capacity`, `backing` and `conferrable` are inherited OPTIONAL, and here
    // that is not a formality: this view computes one cut, off the node lock,
    // for an AUTHENTICATED caller only, and omits all three for an anonymous
    // one. A wallet that cannot sign yet reads its own detail
    // anonymously, so every reader treats absence as "not known yet" and
    // never renders it as a zero.

    joined_epoch: number;
    operation_bond?: OperationBondView;
    is_validator: boolean;
    /** The consensus key the ledger registers for this member, hex, or null. */
    consensus_key: string | null;
    /**
     * **The positive balance**: what this member was paid for what it sold
     * and has not yet spent or used to pay a debt down. Spendable with any
     * member, and never beside a debt — a receipt pays down what its receiver
     * owes before anything is held. Sealed like `debt`.
     */
    balance: number;
    /**
     * **What the levy took from this member's negative debt and has not yet
     * given back** (`Member.levied`): a seed member's leg left unpaid for a
     * term is lent by the reserve, then by seed members' balances, then by
     * the parts of every balance past their stamp, then by every balance in
     * proportion to what it holds, and stays the seed member's debt, owed
     * back to them
     * (`ContractOwed` `levy`). What the seed member sells pays it first, and
     * so does what its defaulter pays; the reserve hands it back to the
     * members in proportion to this, before it lends anything new. Nothing
     * comes back from a seed member nobody buys from, and an exit forfeits
     * it. Sealed like `balance`; optional for a node that does not serve it.
     */
    levied?: number | null;
    /** What this member sold in the last term and this one (`SoldView`);
     *  optional for a node that does not serve it. */
    sold?: SoldView;
    /** Each part of `balance` and its stamp, oldest first. Only for a reader
     *  with exact amounts, so absent is "not shown to you", never "no parts". */
    balance_parts?: BalancePartView[];
    beneficiaries?: SupportEdgeView[];
    supporters?: SupportEdgeView[];
    guardian?: GuardianView | null;
    pending_rotation?: { opened_epoch: number } | null;
    /** **A pending exit** (`Member.exit_at`): the day it falls due, or null;
     *  served to the member itself and to a validator only, so absent is
     *  "not shown to you". */
    exit_at?: number | null;
    /** **The member's own count** (`count::Figures`), minor units, to the
     *  member alone: the floor it settles to, the highest point recorded,
     *  what its own offline promises not yet ordered hold, and the ceiling a
     *  pass would carry now. */
    count?: { floor: number; top: number; held: number; ceiling?: number } | null;
    owes: ContractView[];
    /** Rows owed TO this member. A row naming its own debtor where a
     *  creditor would stand — a leg, a `levy` row — is owed to nobody here,
     *  and is listed once, under `owes`. */
    owed: ContractView[];
}

export interface GovernedParamView {
    key: string;
    value: number;
    min: number;
    max: number;
    last_amend_epoch: number | null;
}

export interface ParamsView {
    governed: GovernedParamView[];
    // No admission field of any kind, and the node serves none: an account
    // exists as soon as somebody trades with a key, so "can I join?"
    // is a question with one permanent answer. Three of them were declared
    // here for a trial tier the ledger does not have, so
    // `open_admission` read `undefined` and the wallet's own "join now" path
    // was unreachable — the client describing a rule the ledger never ran,
    // which is the same finding one layer out.
    v_base: number;
    dust: number;
    /** The epochs a stake nobody renews takes to halve at the governed
     *  `StakeDecay` — standing fades unless trade renews it. Null where the
     *  ratio never halves anything; optional for a node that omits it. */
    stake_half_life_epochs?: number | null;
    epoch_secs: number;
    epoch_offset_secs: number;
    min_maturity_epochs: number;
    cover_horizon_epochs: number;
    lapse_epochs: number;
    fade_epochs: number;
    direct_after_own_epochs: number;
    gov_cooldown_epochs: number;
    last_redenom_epoch: number | null;
    /**
     * The operation-bond schedule constants (public chain metadata — they
     * apply identically to every member, and `bond_unit` is just
     * `BondFraction * v_base`, both already in this view).
     *
     * `bond_unit` is the amount one unit of transition class reserves;
     * `bond_free_allowance` is how many bonded writes a member gets per
     * epoch before any reservation is made at all; `bond_release_epochs` is
     * how long a reservation is held before it returns; and after
     * `bond_forfeit_epochs` consecutive saturated epochs a member's held
     * bonds become forfeitable by a permissionless crank.
     *
     * Optional: a node from before these were published simply omits them,
     * and the wallet then falls back to describing the mechanism without
     * quoting figures rather than inventing defaults.
     */
    bond_unit?: number;
    /** The seat unit, `SeatFraction × v_base`: what seating one row holds of
     *  its sponsor's reach. A dial apart from `bond_unit`, so a vote on one
     *  moves nothing the other prices. */
    seat_unit?: number;
    /** The seat unit as a share of `v_base` (`ParamKey::SeatFraction`), the
     *  ratio in force (its range is in `governed`). Optional for a node that
     *  does not serve it. */
    seat_fraction?: number;
    bond_free_allowance?: number;
    bond_release_epochs?: number;
    bond_forfeit_epochs?: number;
}

export interface ProposalView {
    id: number;
    author: number;
    kind: Record<string, any> & { type: string };
    assents: number[];
    /// The live seed behind this proposal, in denomination units — the
    /// numerator of the assent measure as the ledger weighs it: each
    /// assenting seed member's declaration less the levy debt it has left
    /// unpaid past the franchise terms (`State::live_seed_minor`).
    assented_seed: number;
    /// The share of the external seed this proposal needs MORE than, as a
    /// fraction (a tie fails): a half for most kinds, two thirds for whatever
    /// changes who orders the ledger (`ValidatorPower`, `SeedAmendment`, and
    /// `Suspend`/`Unsuspend` of a member holding voting power) —
    /// `apply::adoption_threshold`, read off state by the node rather than
    /// re-derived here.
    threshold: number;
    enacted: boolean;
    /// **The epoch its wait started**, while the live roll carries it only
    /// because seed members' votes have lapsed for silence
    /// (`Proposal.waits_from`), and on an enacted proposal that waited, the
    /// record that it did; absent on one that waits, or waited, for nothing.
    waits_from?: number;
    /// The epoch it takes effect if the live roll still carries it then:
    /// three of the chain's terms after its wait started
    /// (`apply::takes_effect_at`). Absent while it waits for nothing.
    takes_effect_at?: number;
}

/** A recorded partner set as `/proposals` discloses it: one row a validator. */
export interface PartnerSetRowView {
    consensus_key: string;
    power: number;
}

/** An opening, as `/proposals` serves the kind (`disclose::proposal_kind_view`). */
export interface OpenCorridorKindView {
    type: 'open_corridor';
    partner_chain_id: string;
    partner_set: PartnerSetRowView[];
    partner_height: number;
    partner_unit: number;
    /** Whether the community forwards onward to the partner from the opening. */
    forwarding: boolean;
}

/** A repointing, as `/proposals` serves the kind. */
export interface RepointCorridorKindView {
    type: 'repoint_corridor';
    partner_chain_id: string;
    new_chain_id: string;
    partner_set: PartnerSetRowView[];
    partner_height: number;
    partner_unit: number;
    /** The dial as the vote leaves it. */
    forwarding: boolean;
}

/** The forwarding switch, as `/proposals` serves the kind: a dial at more than the half, on an open corridor. */
export interface CorridorForwardsKindView {
    type: 'corridor_forwards';
    partner_chain_id: string;
    forwarding: boolean;
}

export interface ProposalsView {
    proposals: ProposalView[];
    /// The denominator of the assent measure: the LIVE roll, every external
    /// commitment the community has made, genesis plus every endorsed
    /// amendment, less what defaulted founders have left unpaid past the
    /// franchise terms (`State::live_external_minor`), which is the figure
    /// the ledger enacts on. NOT a member count — governance answers to the
    /// ceremony, not to a headcount. `/network`'s `external_seed` is the
    /// declarations themselves.
    external_seed: number;
    theta_adopt: number;
}

/**
 * A corridor, as `GET /corridors` lists it (`views::corridors_on`): a page of
 * at most 256 rows by partner id (`?after=<id>` for the rest, which this
 * wallet does not read), and `GET /corridors/<partner>` one row.
 */
export interface CorridorView {
    partner: string;
    /** The member row that stands for the corridor on this ledger. */
    row: number;
    status: 'open' | 'closed';
    /** The recorded partner set's fingerprint, the one an operator compares with what the partner publishes. */
    fingerprint: string;
    partner_height: number;
    /** **The epoch the recorded set was recorded or last read again** (`Corridor.recorded_epoch`): the ledger
     *  counts what its keys attest for 90 epochs from it and no longer (`ET-COR-017`), and the node reads the
     *  set again at half that. */
    recorded_epoch: number;
    next_send: number;
    next_mirror: number;
    /** How many of the partner's numbers past `next_mirror` are mirrored, forwarded or refused already while the watermark waits. */
    handled_ahead: number;
    /** The partner's numbers this ledger forwarded on and awaiting their onward send's word. */
    forwards_pending: number;
    sends_in_flight: number;
    /** **Whether this community forwards onward to the partner** (`Corridor.forwarding`):
     *  a send another partner's member routes on through this corridor is
     *  carried. The ledger's dial. */
    forwarding: boolean;
    /** **The rate a mirror pays here**: this ledger's minor units per one of
     *  the partner's, times 10^9 (`corridor.ts::RATE_ONE_PPB` is one to one),
     *  the dial a `CorridorRate` vote moves. The ledger's. */
    rate_ppb: number;
    /** The partner's unit as recorded: its `v_base` in its own minor units. */
    partner_unit: number;
    /** The partner height the unit was read at. */
    unit_height: number;
    /** **The rate the PARTNER's ledger pays for its corridor to us**, its minor
     *  units per one of ours times 10^9, as this node's corridor service last
     *  saw more than a third of its validators attest it; `null` until seen.
     *  The node's own word and never the ledger's: shown as an estimate,
     *  unconfirmed, and never compared across nodes (`corridor.ts::payThere`). */
    partner_rate_ppb: number | null;
    /** **Whether the PARTNER forwards onward to us**: its dial on its corridor
     *  to this ledger, as this node last saw it beside its rate; `null` until
     *  seen. The node's word, never the ledger's and never compared across
     *  nodes: what the pay code's `h=` names, "the communities that forward to
     *  mine" (`invite.ts::payHubs`). Never read to route a payment from here. */
    partner_forwarding: boolean | null;
}

/** This chain's unit, as `GET /corridor/unit` serves it (`disclose::corridor_unit`):
 *  what a partner records as `partner_unit`. */
export interface CorridorUnitView {
    chain_id: string;
    /** Its `v_base` in its own minor units. */
    v_base_minor: number;
}

/** A send's status as the partner's vocabulary has it (`SendStatus`); `lost` is one given up, for either of two
 *  causes: unsettled a retention of calendar days after its day (`corridor::sweep_lost`), or still in flight when
 *  the corridor closed. */
export type SendState = 'sent' | 'mirrored' | 'refused' | 'refunded' | 'lost';

/** One of this ledger's sends across a corridor (`GET /corridor/<P>/sends/<member>`). */
export interface CorridorSendView {
    n: number;
    status: SendState;
    /** In minor units, one hundredth of the denomination. */
    amount_minor: number;
    /** The calendar day of the send, the partner's wait counts from. */
    day: number;
    /** The key the partner is asked to pay, hex: on the route's last chain where there is one. */
    beneficiary: string;
    /** **The chains the payment goes on to past the partner**, in order;
     *  empty for a payment to the partner's own member. */
    route: string[];
    /** Where the send is a hub's forward of a payment that came in from
     *  another corridor: that partner and its number there. Never a member's
     *  own send. */
    forwarded_from: ForwardedFromView | null;
}

/** A forward's origin (`corridor::ForwardedFrom`): the partner it came in from and its number there. */
export interface ForwardedFromView {
    partner: string;
    n: number;
}

/** A partner of this ledger that forwards onward to the chain asked about. */
export interface RouteViaView {
    /** This ledger's partner, holding an OPEN FORWARDING corridor to the chain asked about, as its validators attested to the node. */
    partner: string;
    /** This ledger's rate for its corridor to that partner (a mirror here pays at it). */
    rate_ppb: number;
    /** The partner's rate for its corridor to us, the node's word; `null` until seen. */
    partner_rate_ppb: number | null;
    /** The destination's rate toward the chain before it (the partner, or `next`) as that chain's node last saw it: a word of a word; `null` until seen. */
    onward_rate_ppb: number | null;
    /**
     * Set on a search two partners deep (`hops=2`): the chain `partner` reaches
     * the destination through, the partner's node's word. Absent on an entry
     * where `partner` itself forwards to the destination.
     */
    next?: string;
    /** `next`'s rate toward `partner`, the partner's node's word; `null` until seen. Only beside `next`. */
    next_rate_ppb?: number | null;
}

/**
 * **How this ledger reaches a chain**, as the member's own node answers
 * `GET /corridor/route?to=<chain>`: `direct` where this ledger holds an open
 * corridor to it, and `via` this ledger's partners that hold an open
 * forwarding corridor to it or, where none does, that reach it through one
 * chain of their own (`next`). The node's word, read once when a code from
 * that chain is scanned (`corridor.ts::planRoute`), never polled.
 */
export interface RouteView {
    to: string;
    direct: boolean;
    via: RouteViaView[];
}

/** A chain's validator set, as `GET /network/validators` serves it. */
export interface ValidatorsView {
    chain_id: string;
    validators: { consensus_key: string; power: number }[];
}

/** The evidence a corridor transition carries, as the node's JSON writes it
 *  (protocol 12): no height of its own, each attestation `[consensus key,
 *  the partner height its node answered at, signature]`. */
export interface Evidence {
    path: string;
    /** The partner's served bytes, a list of numbers on the wire. */
    body: number[];
    nonce: number[];
    attestations: [Key, number, number[]][];
}

/**
 * Which member holds this public key or address (hex, no `0x` for a key)?
 * The restore-from-phrase and await-admission lookup.
 *
 * The node resolves an address only for an authenticated member (or a
 * validator), and a caller in either of those flows has no member id yet —
 * so it cannot use the id-addressed header, and passes a key-addressed proof
 * instead (`lib/viewer.ts::keyProof`). Without one the read carries the acting
 * member's credential, and with neither it is anonymous and the node answers
 * `forbidden` for anything that does resolve.
 */
export interface WhoisResult {
    member: number | null;
    address?: string | null;
    error?: string;
}

/** A multi-party transaction collecting signatures on the node. */
export interface PendingEntryView {
    digest: string;
    tx: Record<string, any>;
    /**
     * The envelope fields fixed by whoever OPENED this proposal. A
     * co-signer's client MUST read these back from here rather than
     * generate its own — the node recomputes the digest it verifies a
     * signature against from `(tx, nonce, not_after_epoch)`, so a co-sign
     * carrying a different nonce silently lands in a NEW (never-completing)
     * pool entry instead of this one. See `lib/submit.ts::signPending`.
     */
    nonce: number[];
    not_after_epoch: number;
    required: Party[];
    min_sigs: number;
    initiator: number;
    /** Who opened it: the initiator, or the invited KEY whose first purchase
     *  this is, in which case `initiator` is the inviting member the entry
     *  is charged to. */
    opener?: Party;
    created_secs: number;
    signed_by: Party[];
    /**
     * **The corridor the node opened this entry for**, `null` for one a party
     * opened: the partner chain and the number of its send the mirror pays.
     * The entry's `tx` is then a `CorridorMirror` the beneficiary signs; the
     * node opened it on the partner's evidence and it is held to the same
     * acceptance rule as any sale (`lib/corridor.ts`).
     */
    corridor?: {
        partner: string;
        n: number;
        /** **The rate the mirror signs**, the corridor's rate in force when the
         *  node opened the entry, as the `tx`'s `rate_ppb` carries it (the
         *  ledger refuses a mirror at another, `ET-COR-014`). The node's word,
         *  held to the `tx` and to `/corridors` (`corridor.ts::mirrorPaid`). */
        rate_ppb?: number;
        /** **What the mirror pays the signer HERE**, in minor units: the
         *  partner's amount at that rate, floored (`corridor::priced`). The
         *  node's word, held by the wallet to the evidence body and the rate
         *  (`corridor.ts::mirrorPaid`). */
        amount_paid_minor?: number;
    } | null;
}

export interface PendingView {
    awaiting_me: PendingEntryView[];
    mine: PendingEntryView[];
}

/**
 * What a transition reserves, quoted by the node from the SAME schedule its
 * gate enforces (`edet_state::bond::bond_multiple`) instead of a copy of the
 * table kept here — a second copy would drift the moment the schedule moved,
 * and a wallet quoting a stale figure is worse than one quoting none.
 *
 * A bond is reserved, never collected: `amount` is encumbered against the
 * submitter's OWN capacity and released after `release_epochs`, credited to
 * nobody. It is not a fee and must never be presented as one — the ledger
 * charges nothing for a write, and no party is ever paid for another
 * member's traffic.
 *
 * Only the class's price is reported. Whether you actually reserve anything
 * depends on your remaining free allowance and headroom, which `/tx/check`
 * deliberately does not carry — reporting them would make it a probe for
 * any member's write ceiling. Read those off your own
 * `MemberDetail.operation_bond`, which is gated.
 *
 * `amount === 0` is a structural guarantee rather than a discount: a
 * repayment (a `Sale` the ledger finds only nets, `lib/repay.ts`), a payment
 * from a balance that only pays the seller's debts down, an exit and the
 * permissionless cranks are priced at zero forever, so a member can always be
 * paid out of a default they could otherwise not afford to leave. **Which
 * sale is one of those is read off the parties' books**, sealed to each
 * other: the node quotes the waiver only as far as the members whose figures
 * it reads have signed this envelope — a repayment to either party, a payment
 * down once both have — and otherwise the class's price, marked `at_most`.
 */
export interface TxBondView {
    amount: number;
    release_epochs: number;
    /**
     * The amount is a CEILING: at most one bond unit, and nothing where the
     * sale only pays the seller's debts down, which the ledger decides when
     * it commits. Served where the waiver reads a figure the node may not
     * read to this caller — the other party's balance or book, before that
     * party has signed this envelope, or the flow committed through a seed
     * member, for a `DeclareSeed` lowering short of a step quoted to anybody
     * but that member, a validator or an envelope the member signed, where
     * the ledger decides at the floor (`views::quoted_multiple`). Absent: the
     * amount is the schedule's for this very draft.
     */
    at_most?: boolean;
    /**
     * Whether the free allowance can cover this transition AT ALL — which is a
     * different question from whether any of it is left. A trade naming a key
     * with no row seats one, and a seat is never allowance-covered, so a member
     * holding every free action of the epoch is still charged for it.
     *
     * Served to a party only, and absent from a node predating it: absent
     * means unknown, and the wallet then says what it always said.
     */
    allowance_applies?: boolean;
}

/** Result of the node's dry-run, with the bond that transition would reserve. */
export interface CheckResult {
    ok: boolean;
    code?: string;
    /** Absent from a node predating the bond disclosure. */
    bond?: TxBondView;
    /**
     * **What a sale books, as the ledger would book it now**, in major units:
     * the cover and the IOU the seller holds (`sale::sale`, the release-first
     * search included). Served where the outcome is served to the caller — a
     * party the dry run executed as — and absent where nothing books, so the
     * payment line shows it as exact where it is and as bounds otherwise
     * (`trade.ts::paymentLine`).
     */
    booked?: BookedView;
}

/** What a sale books, in major units (`CheckResult.booked`). */
export interface BookedView {
    /** The cover: what the buyer owes the community, and what the seller is
     *  paid for it, exactly this. */
    covered: number;
    /** The IOU the seller holds on the buyer. */
    uncovered: number;
}

/** A record's inclusion proof, with the root and height it is against. */
export interface ProofReply {
    height: number;
    app_hash: string;
    /** The verified proof, or null — see `fetchProof` for what null means. */
    proof: InclusionProof | null;
}

export type TxOutcomeStatus = 'ok' | 'rejected' | 'pending' | 'unknown';

/**
 * Whatever this replica knows about a submitted transaction, by its content
 * hash (`SignedTx::hash()` on the node — sha256 of the bincode-encoded
 * signed transaction, distinct from the signing payload `lib/txdigest.ts`
 * computes): `"ok"`
 * once it committed and applied cleanly, `"rejected"` with the ET code if
 * it committed but was rejected at apply-time, `"pending"` while still
 * queued/uncommitted, or `"unknown"` otherwise (bad hash, never seen, or
 * evicted from the node's bounded outcome window). See
 * `crates/node/src/serve/views/dry_run.rs::tx_outcome`.
 */
export interface TxOutcomeView {
    status: TxOutcomeStatus;
    code?: string;
}

/**
 * **What `/tx` answers** (`driver::submit_answer`): whether the node queued
 * the envelope, and where it did not, `refused`, the code of the screen that
 * refused it (`crates/node/src/serve/refusal.rs`, or the ledger's own code
 * where one means the same refusal). Absent from a node that predates it,
 * which names nothing — never a bad signature by default.
 */
export interface SubmitResult {
    queued: boolean;
    refused?: string;
    hash?: string | null;
}
