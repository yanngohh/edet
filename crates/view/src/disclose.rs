//! **What a viewer may see.** The per-viewer rules the node's read views
//! apply — which amounts are exact and which are bucketed, which counterparties
//! are named, which relationship and bond fields exist at all — and the JSON
//! each view is built as.
//!
//! One implementation, because a second one drifts: the node serves these
//! shapes (`just view-shape-check` pins what it serves) and a simulated member
//! reads the same ones, so the blindness a member has in production is the
//! blindness it has in a simulation by construction rather than by agreement.
//! What stays with the node is what only a node has: paging over a lock, the
//! capacity cache, proofs, the mempool.

use serde_json::{json, Value};

use edet_state::types::{ContractStatus, MemberStatus, Owed, ParamKey, Party, ProposalKind};

use crate::hex32;
use crate::pending::{Origin, PendingEntry, PendingPool};

pub fn status_str(s: MemberStatus) -> &'static str {
    match s {
        MemberStatus::Active => "active",
        MemberStatus::Suspended => "suspended",
        MemberStatus::Exited => "exited",
    }
}

pub fn owed_str(o: Owed) -> &'static str {
    match o {
        Owed::Purchase => "purchase",
        Owed::Creditor => "creditor",
        Owed::Community => "community",
        Owed::Paid => "paid",
        Owed::Levy => "levy",
    }
}

pub fn contract_status_str(s: ContractStatus) -> &'static str {
    match s {
        ContractStatus::Active => "active",
        ContractStatus::Settled => "settled",
        ContractStatus::Expired => "expired",
        ContractStatus::Cured => "cured",
    }
}

/// The `SealAmounts` charter policy (governable, `params.seal_amounts`),
/// finally consulted somewhere. When armed (>= 0.5), read views replace a
/// precise denomination amount with its power-of-two magnitude bucket
/// (`edet_kernel::bucket::pow2_bucket`) instead of the exact figure — e.g.
/// an outstanding balance of 700 reads as 1024, not 700 — for whichever
/// caller doesn't qualify for the exact figure. `visible_amount` (below) is
/// the per-viewer entry point every call site now uses; this function is
/// its "otherwise" case and the no-viewer (`viewer_is_party == false`)
/// behavior every read produced before per-viewer visibility landed.
pub fn seal_amount(st: &edet_state::State, x: f64) -> f64 {
    if st.params.seal_amounts >= 0.5 {
        edet_kernel::bucket::pow2_bucket(x)
    } else {
        x
    }
}

/// Per-viewer amount visibility: exact for a party to the record, or for a
/// validator — they already attest to state transitions, so blanket visibility
/// matches their role — and bucketed for everybody else. A call site with no
/// resolved identity to check passes `false` and gets the sealed reading.
pub fn visible_amount(st: &edet_state::State, x: f64, viewer_is_party: bool) -> f64 {
    if viewer_is_party {
        x
    } else {
        seal_amount(st, x)
    }
}

/// `visible_amount` for a stored amount. The ledger holds minor units and the
/// wire speaks major ones: THIS is the edge the conversion belongs at, and the
/// only one on the read path.
pub fn visible_minor(st: &edet_state::State, x: u64, viewer_is_party: bool) -> f64 {
    visible_amount(st, edet_state::State::from_minor(x), viewer_is_party)
}

/// the visibility default: a validator sees exact everything (they already attest
/// to state transitions, so blanket visibility matches their role). Shared
/// by every view below that needs to know "is this viewer a validator".
pub fn viewer_is_validator(st: &edet_state::State, viewer: Option<u64>) -> bool {
    viewer.map(|v| st.validators.contains_key(&v)).unwrap_or(false)
}

/// **Who reads a row's figures exact** (`full_access`), the one place the
/// sealing policy decides it for a member's row and detail: the member
/// themself, and a validator. And a CORRIDOR ROW (`Member.corridor`), whose
/// OWN figures are served exact to every caller, anonymous included, whatever
/// `seal_amounts` says: its negative debt, its debt, what it has in default,
/// its seats and bonds, its sales, the corridor it is.
///
/// The exception is the design's, not a convenience: a community's position
/// toward another community is public (what it holds of the partner's
/// payments, what it owes them). A row nobody signs for has no holder whose
/// privacy a bucket would protect, and bucketing its balance would hide from
/// the members who stake it the one figure they stake it by.
///
/// **The crossing itself is sealed like a domestic purchase**: what the row
/// shares with a COUNTERPARTY, the contract rows it is a party to and the
/// stakes its payers placed on it, is served under the ordinary policy
/// (`counterparty_access`), exact to the other party and to validators and
/// bucketed, or not listed, for everybody else. The widening is the row's
/// own figures, never its counterparties'.
pub fn full_access(st: &edet_state::State, m: &edet_state::types::Member, viewer: Option<u64>) -> bool {
    counterparty_access(st, m, viewer) || m.corridor.is_some()
}

/// **Who reads exact what a row shares with its counterparties**: the edges
/// its member detail lists (the contracts it owes and is owed, the stakes on
/// it) beside a viewer who is a party to the edge. The member themself and a
/// validator, and nobody else, whatever the row is: a corridor row's contract
/// rows and backers are its senders' and beneficiaries' purchases, sealed as
/// any purchase is (`full_access` widens the row's own figures only).
pub fn counterparty_access(st: &edet_state::State, m: &edet_state::types::Member, viewer: Option<u64>) -> bool {
    viewer_is_validator(st, viewer) || viewer == Some(m.id)
}

/// **The address a row serves: the one it was given when it was seated**
/// (`Member.address`, `State::address_of` of this chain's id and the key it
/// was seated with), never re-derived from the keys it holds now. A guardian
/// rotation keeps it, so a code or a contact naming the account still reaches
/// it; and it is bound to the chain, so the same key seated on two ledgers is
/// two accounts with two addresses, and an address scanned against the wrong
/// ledger names nobody there rather than a stranger.
///
/// **A member id must never appear here.** Ids are dense and assigned per
/// ledger, so id 7 on one ledger and id 7 on another are different people; an
/// address derived from an id would be byte-identical for those two
/// strangers. Resolving an address to a LOCAL id is `whois`, which is the
/// only place a local id should ever come from.
///
/// `None` for a corridor row, which holds no key and was given none.
pub fn member_address_bytes(m: &edet_state::types::Member) -> Option<[u8; 20]> {
    m.address
}

/// **The address a key with no row will be given on `chain_id`**
/// (`State::address_of`, the one derivation, pinned by its vector): what a
/// newcomer's wallet shows before the trade that seats it, and what the
/// account's address is once it is seated with this key.
pub fn key_address_bytes(chain_id: &str, key: &edet_state::types::Key) -> [u8; 20] {
    edet_state::State::address_of(chain_id, key)
}

/// Wallet-like address for a member: `0x` + `member_address_bytes`, hex, or
/// `None` for a corridor row.
pub fn member_address(m: &edet_state::types::Member) -> Option<String> {
    member_address_bytes(m).map(|a| address_hex(&a))
}

/// **The address as a row serves it**: `null` for a corridor row, which holds
/// no key and has no address; it is named by its `corridor` field instead,
/// and `whois` never resolves an address to one (`NodeCore::resolve_address`).
pub fn address_value(m: &edet_state::types::Member) -> Value {
    match member_address(m) {
        Some(a) if m.corridor.is_none() => json!(a),
        _ => Value::Null,
    }
}

/// **The keys a row serves where `keys` is served**: the keys it signs with
/// (`keys`) and the keys a guardian rotation took it off (`retired_keys`),
/// which still name it and sign nothing, each as hex.
pub fn keys_fields(out: &mut serde_json::Map<String, Value>, m: &edet_state::types::Member) {
    out.insert("keys".into(), json!(m.keys.iter().map(hex32).collect::<Vec<_>>()));
    out.insert("retired_keys".into(), json!(m.retired_keys.iter().map(hex32).collect::<Vec<_>>()));
}

/// `0x` and the address bytes, hex.
pub fn address_hex(bytes: &[u8; 20]) -> String {
    let mut s = String::with_capacity(42);
    s.push_str("0x");
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// A member whose capacity the caller did not hold when the row was built: the
/// node computes it off its lock and patches it into the row.
#[derive(Clone, Copy, Debug)]
pub struct PendingCapacity {
    pub id: u64,
    pub full_access: bool,
    /// Whether the member may originate. Capacity is zero by rule for one who
    /// may not, while what they may CONFER still reads the graph.
    pub active: bool,
    /// The covered credit this member carries that the seed still stands
    /// behind, in minor units (`State::carried_minor`): what `backing` adds to
    /// the capacity once it is known.
    pub carried: u64,
}

impl PendingCapacity {
    /// The capacity to serve once the raw cut into this member is known.
    pub fn capacity(&self, raw: f64) -> f64 {
        if self.active {
            raw
        } else {
            0.0
        }
    }

    /// `State::backing` once the raw cut into this member is known.
    pub fn backing(&self, raw: f64) -> f64 {
        backing_of(self.capacity(raw), self.carried)
    }
}

/// **What the community stands behind a member altogether**: `capacity` plus
/// the covered credit they carry that the seed still stands behind —
/// `State::backing`, from its two parts.
///
/// In minor units, so the sum is the ledger's and not a float's: a capacity
/// read off the graph is `from_minor` of an integer, and `to_minor` inverts
/// that exactly.
pub fn backing_of(capacity: f64, carried: u64) -> f64 {
    edet_state::State::from_minor(edet_state::State::to_minor(capacity).saturating_add(carried))
}

/// Every member's covered credit the seed still stands behind, by debtor, in
/// minor units (`State::carried_by_debtor`): the half of `State::backing` that
/// is a sum over obligations rather than a cut.
///
/// One pass over the book, so a listing that serves many rows pays for the
/// book once rather than once per row.
pub fn covered_carried(st: &edet_state::State) -> std::collections::BTreeMap<u64, u64> {
    st.carried_by_debtor()
}

/// One member's covered credit the seed still stands behind
/// (`State::carried_minor`), for a caller reading one row.
fn carried_by(st: &edet_state::State, id: u64) -> u64 {
    st.carried_minor(id)
}

/// One row of `/members`, as `viewer` may see it — `member_row_with`, reading
/// the member's carried credit off the book.
pub fn member_row(
    st: &edet_state::State,
    m: &edet_state::types::Member,
    viewer: Option<u64>,
    cached: &dyn Fn(u64) -> Option<f64>,
) -> (Value, Option<PendingCapacity>) {
    member_row_with(st, m, viewer, cached, &|id| carried_by(st, id))
}

/// One row of `/members`, as `viewer` may see it.
///
/// `cached` answers the raw cuts its caller already holds, and `carried` the
/// covered credit each member carries (`covered_carried`); a row whose
/// cut it does not answer, for a viewer who may see one, comes back without
/// `capacity` and `backing` and with the `PendingCapacity` the caller still
/// owes it.
/// The default resolution for the risk signals: they stay advisory-visible to
/// any AUTHENTICATED member, not just parties — pricing a stranger's risk
/// before transacting is the whole reason `members` exposes them (see the
/// rulebook's endpoint table, `/member/:id`). A
/// fully anonymous/unauthenticated caller sees none of it (these are risk
/// signals, not amounts a pow2 bucket could desensitize, so there is no
/// partial/bucketed middle ground here).
pub fn member_row_with(
    st: &edet_state::State,
    m: &edet_state::types::Member,
    viewer: Option<u64>,
    cached: &dyn Fn(u64) -> Option<f64>,
    carried: &dyn Fn(u64) -> u64,
) -> (Value, Option<PendingCapacity>) {
    let reputation_visible = viewer.is_some();
    let mut pending = None;
    let full_access = full_access(st, m, viewer);
    let mut entry = serde_json::Map::new();
    entry.insert("id".into(), json!(m.id));
    entry.insert("address".into(), address_value(m));
    // The partner chain this row is the corridor to, `null` for every other
    // row: public, so a wallet labels the counterparty of a corridor payment.
    entry.insert("corridor".into(), json!(m.corridor));
    // The rulebook's endpoint table makes id, address and status the public
    // row. Keys are what a member's wallet needs to name a counterparty as a signer, so they are
    // gated to an authenticated viewer rather than published.
    if viewer.is_some() {
        keys_fields(&mut entry, m);
    }
    entry.insert("status".into(), json!(status_str(m.status)));
    // Absent means "not known for this read", never zero: the client
    // reads a missing risk input as unknown and holds, which is the
    // answer a member can act on. A zero would read as "nobody backs
    // them". `backing` is present exactly when `capacity` is.
    if viewer.is_some() {
        let owed = PendingCapacity {
            id: m.id,
            full_access,
            active: matches!(m.status, MemberStatus::Active),
            carried: carried(m.id),
        };
        // A member who cannot originate is answered first: zero by rule, and
        // no query to run for it, whatever a cache holds for the graph.
        let raw = if owed.active { cached(m.id) } else { Some(0.0) };
        match raw {
            Some(raw) => {
                entry.insert("capacity".into(), json!(visible_amount(st, owed.capacity(raw), full_access)));
                entry.insert("backing".into(), json!(visible_amount(st, owed.backing(raw), full_access)));
            }
            None => pending = Some(owed),
        }
    }
    entry.insert("debt".into(), json!(visible_minor(st, m.debt_out, full_access)));
    // The balance beside the debt, sealed alike: what a seller reads to say,
    // before it signs, how much of a purchase the buyer's balance pays.
    entry.insert("balance".into(), json!(visible_minor(st, m.pos, full_access)));
    if viewer.is_some() {
        entry.insert("stood".into(), stood_view(st, m, viewer, full_access));
    }
    // Whether this account stands behind others, and for how much.
    // Public, and deliberately so: it is an accepted liability rather
    // than a rank, and somebody deciding whether to trade should be
    // able to see who is carrying the community.
    if let Some(&seed) = st.seed_members.get(&m.id) {
        entry.insert("seed".into(), json!(edet_state::state::State::from_minor(seed)));
    }
    if reputation_visible {
        insert_reputation(&mut entry, st, m, full_access);
    }
    (Value::Object(entry), pending)
}

/// **Who stands behind this row's first purchase, while the window stands**
/// (`Seat.stood`): the member that bought from it to seat it, the last epoch
/// of the window, and what that member paid, `up_to`, the most its guarantee
/// covers. `null` once the window is spent or has passed, and on every row
/// seated otherwise. What a seller reads before it signs, beside the buyer's
/// capacity: a newcomer with no cover of its own is covered on that member's
/// standing, and the line must not promise an IOU the ledger never books. To
/// an authenticated viewer, as the risk signals are; `up_to` an amount sealed
/// as any is, exact to the row, a validator and the member it names, which
/// paid it.
fn stood_view(st: &edet_state::State, m: &edet_state::types::Member, viewer: Option<u64>, full_access: bool) -> Value {
    match m.seat.as_ref().and_then(|s| s.stood) {
        Some(stood) => json!({
            "by": stood.by,
            "until": stood.until,
            "up_to": visible_minor(st, stood.up_to, full_access || viewer == Some(stood.by)),
        }),
        None => Value::Null,
    }
}

/// The advisory reputation fields, as amounts like every other on a row: in
/// MAJOR units, exact for the member themself or a validator and sealed for
/// everybody else. All three are kept in minor units and cross the edge here.
fn insert_reputation(
    out: &mut serde_json::Map<String, Value>,
    st: &edet_state::State,
    m: &edet_state::types::Member,
    full_access: bool,
) {
    out.insert("open_default".into(), json!(visible_minor(st, m.rep.open_default, full_access)));
    out.insert("d_in".into(), json!(visible_minor(st, m.rep.d_in_minor, full_access)));
    out.insert("d_out".into(), json!(visible_minor(st, m.rep.d_out_minor, full_access)));
}

/// The contract view's row in the rulebook's endpoint table: `debtor`/`creditor` (counterparty identity) and
/// the arbitration tribunal are exact only for a party (debtor, creditor, the
/// member named as guarantor, a named arbiter) or a validator — ABSENT
/// otherwise, per the default
/// resolution (hidden, not pseudonymized: bucketing the amount alone still
/// leaks the graph edge if the identity stays attached, per §Model). `viewer =
/// None` (no viewer threaded at all) behaves exactly like a non-party: the
/// node's sealed/unsealed unit tests call this with `None`.
pub fn contract_view(c: &edet_state::types::Contract, st: &edet_state::State, viewer: Option<u64>) -> Value {
    let is_validator = viewer_is_validator(st, viewer);
    // **The guarantor is a party to the risk**: the member that stands
    // behind a newcomer's first purchase owes the community what it covered
    // if the newcomer does not pay, and may not leave while it stands. An
    // inviter is the creditor too; a member that bought from the newcomer
    // is neither, and was shown the row as a stranger is.
    let is_party = viewer
        .map(|v| v == c.debtor || v == c.creditor || Some(v) == c.guarantor)
        .unwrap_or(false);
    let full = is_party || is_validator;
    let is_named_arbiter = viewer
        .and_then(|v| c.arb.as_ref().map(|t| t.arbiters.contains(&v)))
        .unwrap_or(false);
    let arb_access = full || is_named_arbiter;

    let mut out = serde_json::Map::new();
    out.insert("id".into(), json!(c.id));
    if full {
        out.insert("debtor".into(), json!(c.debtor));
        out.insert("creditor".into(), json!(c.creditor));
        // The member that invited the debtor and stands behind this, its
        // first purchase, until it is paid or the loss lands on them: a party
        // to the risk, so served to the parties.
        out.insert("guarantor".into(), json!(c.guarantor));
    }
    out.insert("outstanding".into(), json!(visible_minor(st, c.outstanding, full)));
    out.insert("original".into(), json!(visible_minor(st, c.original, full)));
    out.insert("status".into(), json!(contract_status_str(c.status)));
    out.insert("maturity_epoch".into(), json!(c.maturity_epoch));
    out.insert("created_epoch".into(), json!(c.created_epoch));
    // The horizon base, which a subrogated piece inherits where
    // `created_epoch` restarts.
    out.insert("accepted_epoch".into(), json!(c.accepted_epoch));
    // WHOM the row is owed to, which decides where a payment on it goes: a
    // purchase's covered part to the community and its uncovered part to the
    // seller (`purchase`), an IOU or remnant wholly to its creditor
    // (`creditor`), a seed member's leg to the community for a term and, once
    // it fell due unpaid, partly back to the holders as the levy lends it a
    // slice a boundary (`community`, with `lent` below), the same leg once the
    // levy has lent all of it (`levy`: still the seed member's own debt,
    // debtor == creditor, owed back to the holders the levy took from,
    // uncovered and holding nothing), and nobody for the record of a purchase
    // paid from a balance (`paid`).
    // Not an amount, so public as the status is.
    out.insert("owed".into(), json!(owed_str(c.owed)));
    // The two parts themselves, amounts sealed like `outstanding`: what any
    // balance the debtor receives pays down, and what goes to the creditor.
    out.insert("community_part".into(), json!(visible_minor(st, c.community_part(), full)));
    out.insert("creditor_part".into(), json!(visible_minor(st, c.creditor_part(), full)));
    // **What of a leg the levy has lent** (`Contract.lent`), slice by slice
    // over the term after its date: owed back to the holders it took from,
    // the leg's `creditor_part`, while `community_part` is what is still owed
    // to the community; all of it on a `levy` row, zero on every row that is
    // no leg past its date. An amount, sealed like `outstanding`.
    out.insert("lent".into(), json!(visible_minor(st, c.lent, full)));
    // What its creditor may take IN KIND, two signatures and no delivery: the
    // creditor part, less the leg a seed member still owes for this very
    // piece, to the community or lent back by the levy
    // (`edet_state::in_kind_part`); the rest is paid by what the debtor
    // sells. An amount, sealed like the parts.
    out.insert("in_kind".into(), json!(visible_minor(st, edet_state::in_kind_part(st, c), full)));
    // The one fact a creditor most needs about a claim: does the community
    // stand behind it, or am I carrying it alone (§Recourse)? Public, because it is
    // not an amount and hiding it would leave a creditor unable to price the
    // difference the whole tier exists to express.
    out.insert("covered".into(), json!(c.covered));
    // And how much of it is the creditor's own: a claim is covered as far as
    // the debtor's capacity reached when it was lent, and uncovered above it.
    // An amount, so sealed on the same access as `outstanding`.
    out.insert("uncovered".into(), json!(visible_minor(st, c.uncovered, full)));
    if arb_access {
        // `award_cap` is an amount like `outstanding`: stored in minor units,
        // served in major ones and sealed on the same access. A named arbiter
        // who is not a party reads the contract's amounts bucketed, and the
        // cap bounds the same claim, so it is bucketed for them too.
        out.insert(
            "arb".into(),
            json!(c.arb.as_ref().map(|t| json!({
                "arbiters": t.arbiters.iter().copied().collect::<Vec<_>>(),
                "quorum": t.quorum,
                "window_epochs": t.window_epochs,
                "award_cap": visible_minor(st, t.award_cap, full),
            }))),
        );
        out.insert("arb_attested".into(), json!(c.arb_attestations.keys().copied().collect::<Vec<_>>()));
        out.insert("arb_awarded".into(), json!(c.arb_awarded));
        // What the panel's median minted, once it has: the buyer's refund,
        // paid from the seller's balance and booked as an IOU for the rest.
        out.insert("arb_award".into(), json!(visible_minor(st, c.arb_award, full)));
    }
    Value::Object(out)
}

/// Patch the figures a cut decides into a row built without them: `capacity`
/// and `backing`, sealed by `seal` (`visible_amount` on the policy the caller
/// holds). `raw` is the unconditioned cut into the member.
pub fn fill_row(
    entry: &mut serde_json::Map<String, Value>,
    p: &PendingCapacity,
    raw: f64,
    seal: &dyn Fn(f64, bool) -> f64,
) {
    entry.insert("capacity".into(), json!(seal(p.capacity(raw), p.full_access)));
    entry.insert("backing".into(), json!(seal(p.backing(raw), p.full_access)));
}

/// `fill_row` for a member detail, which also serves `conferrable`: for a
/// seed member it is their seed and was served with the rest of
/// the detail, and for anybody else it is the same cut as their capacity,
/// read without the status gate.
pub fn fill_detail(
    entry: &mut serde_json::Map<String, Value>,
    p: &PendingCapacity,
    raw: f64,
    seal: &dyn Fn(f64, bool) -> f64,
) {
    fill_row(entry, p, raw, seal);
    if !entry.contains_key("conferrable") {
        entry.insert("conferrable".into(), json!(seal(raw, p.full_access)));
    }
}

/// One member, as `viewer` may see them: the node's `/member/:id`, with its
/// one cut and its operation-bond figures computed in place. A caller holding
/// a lock it must not hold across a max-flow builds the detail with
/// `member_view` and fills it with `fill_detail` and `operation_bond` once
/// they are known.
pub fn member(st: &edet_state::State, id: u64, viewer: Option<u64>) -> Value {
    let (mut value, owed, bond) = member_view(st, id, viewer, &|_| None, &|_| None);
    if let Value::Object(entry) = &mut value {
        if let Some(p) = owed {
            fill_detail(entry, &p, st.capacity_raw(id), &|x, party| visible_amount(st, x, party));
        }
        if let Some(id) = bond {
            entry.insert("operation_bond".into(), operation_bond(st, id));
        }
    }
    value
}

/// **A member's own operation-bond and seat figures**, exact: the
/// `operation_bond` block of its detail, served only to whoever reads its
/// financial family (the member and a validator). Every figure but the counts
/// reads the graph — the seed's reach for the headroom and the floors, the
/// seat reach, one search per buyer for the drawable seats — so a node
/// computes it off the request's worker, under the permit a cut takes, and
/// keeps it with the generation (`Generation::operation_bond`). On the
/// request's worker it cost a 500,000-account node 6 ms of every member's own
/// read.
pub fn operation_bond(st: &edet_state::State, id: u64) -> Value {
    let Some(m) = st.members.get(&id) else {
        return Value::Null;
    };
    json!({
        "encumbered": visible_minor(st, m.bond_enc(), true),
        // The seed's reach and the member's own negative debt, net of
        // debt, encumbrance and forfeit, floored at zero.
        "headroom": visible_amount(st, st.bond_headroom(id), true),
        // The BOND unit (`ParamKey::BondFraction`), what one unit of
        // a transition class reserves.
        "unit": visible_amount(st, st.params.bond_unit(), true),
        // The SEAT unit (`ParamKey::SeatFraction`), what one row holds
        // of its sponsor's reach for the life of the row: a dial apart
        // from the bond, so `seat_reach` is divided by this one.
        "seat_unit": visible_amount(st, st.params.seat_unit(), true),
        // `bond::free_remaining`, never `allowance - used`: the gate
        // grants no allowance at all to a member with nothing to lose
        // (a per-key allowance is the free-signature bound's own defect
        // one layer down), and this line did not know it. Measured
        // measured on the wrong reading: a seed member withdraws, the member's
        // `conferrable` and `bond_headroom` both fall to 0, every write
        // comes back `ET-BND-001`, and their own wallet reported **32 of
        // 32 free actions** in the "good" tone. The gate and the view
        // answer with one function now.
        "free_remaining": edet_state::bond::free_remaining(st, id),
        // **The qualification itself, because the client was
        // re-deriving it.** `allowanceState` compared the `conferrable`
        // above against dust, which is what the gate did when that line
        // was written — and the gate now reads the same quantity GROSS
        // of live credit, so the comparison would have gone quietly
        // wrong in the one direction that matters: a member whose
        // backers were merely busy would be told nobody had backed
        // them. The ledger answers its own question here.
        "established": edet_state::bond::established(st, id),
        // **Whether a proposal of this member's clears the floor**
        // (`bond::has_something_to_lose`, what `apply::propose`
        // reads): `established` without the status, which is
        // `may_govern`'s question, so a suspended seed member may
        // still put its own reinstatement on the record. A seed
        // amendment is exempt from the floor at the ledger.
        "may_propose": edet_state::bond::has_something_to_lose(st, id),
        // **What a row costs, beside what the work costs.** A bond is a
        // rate — it refills every epoch — and a row is a stock, so
        // seating one holds a seat unit of this reach for as long as the
        // row exists and nothing gives it back. Divided by `seat_unit`
        // it is how many more newcomers this member's standing carries,
        // which is a promise the ledger keeps rather than a figure
        // beside it. The seed's reach alone: a balance raises the
        // headroom and seats nobody (`State::can_seat_minor`).
        "seat_reach": visible_amount(st, st.seat_reach(id), true),
        // **Rows this member can seat on the reach of members who owe
        // it**, beside the ones its own reach carries: a seller who
        // only sells has no reach, and a trade seating a newcomer
        // beside them is held on a buyer (`State::drawn_sponsor`).
        // A count of rows, each buyer asked alone as the state
        // stands; the first is exactly the one the gate would take.
        "seats_drawable": st.drawable_seats(id),
        // And the other side of it: rows sellers seated on this
        // member's reach, which it carries for as long as they stand.
        "seats_drawn_on_you": m.drawn.len(),
        // The one self-act the seat paid for, while it is unspent: a
        // newcomer registers guardians once without a co-signer.
        "seat_slot": m.seat_slot,
        "saturated_epochs": m.bond_saturated_epochs,
    })
}

#[cfg(test)]
thread_local! {
    /// Reads that walked the whole book or every stake because the index
    /// they would have read was stale: what a probe reads to say a member's
    /// detail took the index.
    static WALKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// One read that walked: counted for a probe, and nothing outside a test.
fn walked() {
    #[cfg(test)]
    WALKS.with(|w| w.set(w.get() + 1));
}

/// **The rows `debtor` owes, in ascending id**: off the contract book's index
/// where it is fresh (`Book::rows_of`), else a walk of the whole book, which
/// answers the same. A member's detail read walked the book on every call.
fn rows_owed_by(st: &edet_state::State, debtor: u64) -> Vec<&edet_state::types::Contract> {
    let walk = || {
        st.contracts
            .values()
            .map(|c| &**c)
            .filter(|c| c.debtor == debtor)
            .collect::<Vec<_>>()
    };
    match st.contracts.rows_of(debtor) {
        Some(ids) => {
            let rows: Vec<_> = ids.filter_map(|cid| st.contracts.get(&cid).map(|c| &**c)).collect();
            debug_assert!(
                rows.iter().map(|c| c.id).eq(walk().iter().map(|c| c.id)),
                "the book's index answers other rows than its walk for member {debtor}"
            );
            rows
        }
        None => {
            walked();
            walk()
        }
    }
}

/// **The stakes into `debtor` and their readings, in ascending backer**: off
/// the stakes' reverse index where it is fresh (`Stakes::backers_of`, which
/// may still name a backer whose stake is gone, and twice), else a walk of
/// every stake, which answers the same. A member's detail read walked all of
/// them on every call: 28 ms a read at four million stakes.
fn stakes_into(st: &edet_state::State, debtor: usize) -> Vec<(usize, u64)> {
    let walk = || {
        st.edges
            .iter()
            .filter(|((_, d), _)| *d == debtor)
            .map(|(&(c, _), &w)| (c, w))
            .collect::<Vec<_>>()
    };
    if !st.edges.is_indexed() {
        walked();
        return walk();
    }
    let mut backers = st.edges.backers_of(debtor).to_vec();
    backers.sort_unstable();
    backers.dedup();
    let stakes: Vec<(usize, u64)> = backers
        .into_iter()
        .filter_map(|c| st.edges.get(&(c, debtor)).map(|&w| (c, w)))
        .collect();
    debug_assert_eq!(stakes, walk(), "the stakes' index answers other stakes than their walk into {debtor}");
    stakes
}

/// One member, as `viewer` may see them, with the figures a cut decides left
/// to the caller.
///
/// **A cut is a max-flow over the whole edge map**, and this view answers for
/// any caller: `capacity`, `backing` and — for a member who does not
/// seed — `conferrable` are all the one cut into this member. `cached`
/// answers the raw cut when its caller already holds it; otherwise the detail
/// comes back without those three fields and with the `PendingCapacity` its
/// caller still owes it (`fill_detail`). An ANONYMOUS caller is owed nothing
/// and served none of them: capacity is a risk signal, gated exactly as it is
/// on the list, and an unauthenticated flood then costs no query at all.
///
/// **The operation-bond block reads the graph too** (`operation_bond`), for
/// whoever reads the member's financial family: `bond` answers it when its
/// caller already holds it; otherwise the detail comes back without it and
/// with the member the caller still owes it for.
pub fn member_view(
    st: &edet_state::State,
    id: u64,
    viewer: Option<u64>,
    cached: &dyn Fn(u64) -> Option<f64>,
    bond: &dyn Fn(u64) -> Option<Value>,
) -> (Value, Option<PendingCapacity>, Option<u64>) {
    let Some(m) = st.members.get(&id) else {
        return (json!({ "error": "unknown member" }), None, None);
    };
    let mut bond_owed = None;
    let full_access = full_access(st, m, viewer);
    // Who the row's relationship fields and its edges are for: the member
    // themself and a validator, never the corridor exception, which widens
    // the row's own figures only.
    let own_access = counterparty_access(st, m, viewer);
    // The default resolution — see `members`' doc comment on the same
    // rule; applies identically to the single-member detail view.
    let reputation_visible = viewer.is_some();
    // §Standing: guardian/pending_rotation are exact for the member themself, a
    // named guardian, or a validator — hidden (key absent) for everyone else.
    let is_named_guardian = viewer
        .and_then(|v| m.guardian.as_ref().map(|g| g.guardians.contains(&v)))
        .unwrap_or(false);
    let relationship_access = own_access || is_named_guardian;

    // The contract view's row in the rulebook's endpoint table, enforced by what goes INTO these arrays rather
    // than only by what `contract_view` redacts inside them.
    //
    // `contract_view` correctly drops `debtor`/`creditor` for a non-party —
    // and that was defeated by the name of the enclosing array. An entry in
    // member 7's `owes` array IS the fact "7 is the debtor of contract N", so
    // enumerating `/member/0..N` anonymously and unioning by contract id
    // reconstructed every `(debtor, creditor, amount, maturity)` edge the
    // matrix exists to hide, while `/contracts` correctly hid the same edges.
    // Per-field redaction cannot save a value whose position is the
    // disclosure; the composition has to be gated too.
    //
    // A viewer who is a party to a contract already knows that edge, so their
    // own rows stay visible: this narrows to exactly what §Standing grants.
    // A corridor row's edges are listed under the same rule as anybody's
    // (`counterparty_access`): its own figures are public, its purchases are
    // not.
    let edge_visible =
        |c: &edet_state::types::Contract| own_access || viewer.is_some_and(|v| v == c.debtor || v == c.creditor);
    let owes: Vec<Value> = rows_owed_by(st, id)
        .into_iter()
        .filter(|c| c.debtor == id && !matches!(c.status, ContractStatus::Settled))
        .filter(|c| edge_visible(c))
        .map(|c| contract_view(c, st, viewer))
        .collect();
    // A row naming its own debtor where a creditor would stand — a leg, or a
    // debt owed back to the levy — is owed to nobody here, and is listed
    // once, among what the member owes.
    let owed: Vec<Value> = st
        .contracts
        .values()
        .filter(|c| c.creditor == id && c.debtor != id && !matches!(c.status, ContractStatus::Settled))
        .filter(|c| edge_visible(c))
        .map(|c| contract_view(c, st, viewer))
        .collect();

    let mut out = serde_json::Map::new();
    out.insert("id".into(), json!(m.id));
    out.insert("address".into(), address_value(m));
    // See `member_row_with`: the partner a corridor row stands for, or `null`.
    out.insert("corridor".into(), json!(m.corridor));
    if viewer.is_some() {
        keys_fields(&mut out, m);
    }
    out.insert("status".into(), json!(status_str(m.status)));
    // **Capacity: what the community has put behind you.** The one number the
    // whole model produces, and the one a client should lead with. Zero for an
    // account nobody has backed — which is not a rejection and must never be
    // presented as one: first trades are uncovered, they settle, and capacity
    // is their residue. `backing` beside it adds back the covered credit the
    // member carries that the seed still stands behind, which capacity has
    // taken off.
    //
    // What this member may confer on somebody ELSE: their declared seed if
    // they are a seed member, otherwise their own capacity. A different quantity from
    // capacity and not to be conflated with it — capacity is how much the
    // community will carry you, this is how much you may carry others. It
    // costs nothing to give and is not a balance anyone spends.
    let mut pending = None;
    if viewer.is_some() {
        let seeds = st.seed_members.get(&id).copied();
        if let Some(seed) = seeds {
            out.insert("conferrable".into(), json!(visible_minor(st, seed, full_access)));
        }
        let owed = PendingCapacity {
            id,
            full_access,
            active: matches!(m.status, MemberStatus::Active),
            carried: carried_by(st, id),
        };
        // No cut is owed where nothing reads one: a member who cannot
        // originate has capacity zero by rule, and a seed member
        // confers their seed.
        let raw = if !owed.active && seeds.is_some() { Some(0.0) } else { cached(id) };
        match raw {
            Some(raw) => fill_detail(&mut out, &owed, raw, &|x, party| visible_amount(st, x, party)),
            None => pending = Some(owed),
        }
    }
    out.insert("debt".into(), json!(visible_minor(st, m.debt_out, full_access)));
    // **The balance, and the epoch stamped on each part.** Negative debt keeps
    // its value; the stamp, written when the part was created, is the day a
    // listing runs the part down to, and past it the part is parked: the levy
    // for a default's legs lends from parked parts before any younger balance
    // but a seed member's, each holder's part stamped first going first, and
    // a covered debt falling due unpaid is carried by them; the part stamped
    // last is spent first.
    // An amount like `debt`, so sealed on the same access; the dates are
    // served only beside exact amounts, since a part's size is the disclosure.
    out.insert("balance".into(), json!(visible_minor(st, m.pos, full_access)));
    // **What the levy took from this member and has not yet given back**
    // (`Member.levied`): the reserve repays it at each boundary, by tally, out
    // of what seed members pay back on the legs the levy lent them
    // (`sale::hand_back`). An amount like the balance, sealed alike.
    out.insert("levied".into(), json!(visible_minor(st, m.levied, full_access)));
    // **What the member sold in the last term and in this one**
    // (`State::sold_minor`, a tally no rule reads): what its buyers paid it,
    // so an inviter sees a term of its sales beside what it stands behind and
    // members see whether anybody buys from a seed member. Amounts like the
    // balance, sealed alike; the last term's is null until the chain has run
    // one whole (`State::last_term_ran`), so a community's first terms are
    // shown no figure for a term before it.
    let (last_sold, this_sold) = st.sold_minor(id);
    out.insert(
        "sold".into(),
        json!({
            "last_term": st.last_term_ran().then(|| visible_minor(st, last_sold, full_access)),
            "this_term": visible_minor(st, this_sold, full_access),
        }),
    );
    if full_access {
        let parts: Vec<Value> = m
            .pos_parts
            .iter()
            .map(|&(gone, amount)| {
                json!({
                    "amount": edet_state::state::State::from_minor(amount),
                    "gone_epoch": gone,
                })
            })
            .collect();
        out.insert("balance_parts".into(), Value::Array(parts));
    }
    if viewer.is_some() {
        out.insert("stood".into(), stood_view(st, m, viewer, full_access));
    }
    out.insert("is_validator".into(), json!(st.validators.contains_key(&id)));
    // Public like the validator set it keys: every certificate is verified
    // against it, and the member's wallet shows which key its node must hold
    // (a rotation takes effect at the height the ledger names it).
    out.insert("consensus_key".into(), json!(m.consensus_key.map(|k| hex32(&k))));
    out.insert("joined_epoch".into(), json!(m.joined_epoch));
    // **A pending exit** (`Member.exit_at`): the epoch it falls due, or null,
    // to the member themself and a validator. Leaving is the member's own
    // business until it has left, which `status` tells everybody.
    if own_access {
        out.insert("exit_at".into(), json!(m.exit_at));
    }
    // **The member's own count** (`edet_state::count::Figures`): the floor it
    // settles to, the highest point recorded and what between the two its own
    // offline promises not yet ordered hold, positions in minor units as a
    // stretch names them. To the member alone: a seller learns the top and
    // the ceiling from the pass the member shows it, and nobody learns more.
    // The ceiling needs the cut, so the node adds it beside these where it
    // has one (`serve::views::MemberDetail::finish`).
    if viewer == Some(id) && m.corridor.is_none() {
        let f = edet_state::count::Figures::of(st, &m.count);
        out.insert("count".into(), json!({ "floor": f.floor, "top": f.top, "held": f.held }));
    }
    out.insert("owes".into(), Value::Array(owes));
    out.insert("owed".into(), Value::Array(owed));

    // The seed member side, public: an accepted liability, not a rank.
    if let Some(&seed) = st.seed_members.get(&id) {
        let mut seed_view = json!({
            // What they have undertaken to carry, all of it seated by a
            // ceremony — genesis, or a §Governance amendment. There was an
            // `external` field beside this one, carrying the part of a
            // declaration that came from outside the community as opposed
            // to the part declared against standing the community itself
            // conferred. The second kind cannot be declared at all, so the
            // two figures are one and this is it. A view that keeps a field to preserve a
            // contrast the ledger no longer draws is read as a promise.
            "declared": edet_state::state::State::from_minor(seed),
            // What is drawn through them right now, and therefore the
            // floor a withdrawal may not go below (§Stability). Sealed
            // like a row: it moves by exactly each covered amount booked
            // through this seed member, so an exact reading differenced
            // across a block is the figure the contract row rounds.
            "committed": visible_minor(st, st.seed_floor(id), full_access),
            // **The seed it votes with** (`State::live_seed_minor`): the
            // declaration, less what the levy lent of its own legs and it
            // has left unpaid `LEVY_FRANCHISE_TERMS` terms past their
            // dates, and nothing while its vote has lapsed for silence.
            // Sealed like `committed`, since the difference is the
            // lent part of its rows; never above the public declaration.
            "live": visible_minor(st, st.live_seed_minor(id), full_access)
                .min(edet_state::state::State::from_minor(seed)),
        });
        // **The epoch past which its vote lapses unless it signs**
        // (`State::vote_lapses_at`: its last applied signature plus
        // `FRANCHISE_SILENCE_TERMS` terms, none while it is suspended), to the
        // member and a validator, beside the `live` figure the lapse empties. When a member last
        // signed is its own activity, so a bystander reads only what the
        // live figure, sealed, already says.
        if full_access {
            if let (Some(at), Value::Object(o)) = (st.vote_lapses_at(id), &mut seed_view) {
                o.insert("vote_lapses_at".into(), json!(at));
            }
        }
        out.insert("seed".into(), seed_view);
    }

    // **Backers: who has put standing behind this account, and how much.**
    //
    // Served to every member, as `capacity` is: a stake is a creditor's
    // recorded placement, and the model rests on standing being legible to
    // the members. Not to an anonymous caller: a payment writes a stake from
    // payer to payee, so a list served to anybody would date every pair's
    // first trade for a watcher with no account. Absent, never empty, for
    // that caller (not known for this read). The AMOUNTS follow the
    // visibility rule every other amount does, so a non-party member sees
    // the shape of the backing without its size; on a corridor row a stake is
    // what a sender's payment paid down, sealed as the purchase is
    // (`counterparty_access`).
    if viewer.is_some() {
        let backers: Vec<Value> = stakes_into(st, id as usize)
            .into_iter()
            .map(|(c, w)| {
                json!({
                    "member": c as u64,
                    "amount": visible_amount(st, edet_state::state::State::from_minor(w), own_access),
                })
            })
            .collect();
        out.insert("backers".into(), Value::Array(backers));
    }

    if reputation_visible {
        // What is left of reputation once standing is a cut: whether this
        // account is currently in default, and the advisory velocity counters.
        // Settled volume, per-creditor evidence and seed yield were
        // all proxies for "how much does the community back this account", and
        // `capacity` answers that directly.
        insert_reputation(&mut out, st, m, full_access);
    }
    if relationship_access {
        out.insert(
            "guardian".into(),
            json!(m.guardian.as_ref().map(|g| json!({
                "guardians": g.guardians.iter().copied().collect::<Vec<_>>(),
                "threshold": g.threshold,
                "veto_window_epochs": g.veto_window_epochs,
            }))),
        );
        out.insert(
            "pending_rotation".into(),
            json!(m.pending_rotation.as_ref().map(|p| json!({
                "opened_epoch": p.opened_epoch,
            }))),
        );
    }
    // The waterfall graph (§Standing, §Standing): exact only for the member themself or a validator, ABSENT
    // otherwise. A finer per-entry disclosure (a bond's named counterparty,
    // or a listed beneficiary/supporter, seeing just their own entry even
    // without full_access — the rulebook's endpoint table allows this reading) is a plausible
    // refinement left open; this lands the simpler
    // whole-family gate the task's "make ABSENT... when the viewer does not
    // qualify" instruction calls for, all-or-nothing per field family.
    if full_access {
        // Operation bonds: this member's own headroom, reserved against its
        // own traffic and returned on schedule. Never collected, so no balance
        // moves and nobody is credited for another member's writes. The
        // headroom is what the seed reaches the member for PLUS its own
        // negative debt (`State::bond_headroom`), so a shop paid in its sales
        // writes on its balance; and `established` admits a balance at the
        // establishment floor as it admits the reach.
        //
        // Behind `full_access` with the rest of the financial family: how
        // close a member is to its write ceiling is exactly as revealing as
        // its debt. The client needs it to warn BEFORE a member hits the
        // ceiling, which is the difference between a wallet that explains a
        // refusal and one that merely reports it.
        // The block's figures read the graph — a seed's reach, a seat's, a
        // search per buyer it may seat on — so a caller off the request's
        // worker computes them (`bond`, `operation_bond`), once a generation.
        match bond(id) {
            Some(figures) => {
                out.insert("operation_bond".into(), figures);
            }
            None => bond_owed = Some(id),
        }
        // **Directed proceeds**: the share of every receipt this member sends
        // to each beneficiary once its own debts due within
        // `direct_after_own_epochs` are paid, and who sends shares to it. A
        // share needs no approval: it pays the beneficiary's debts, which is
        // never a loss to the beneficiary.
        let beneficiaries: Vec<Value> = m
            .beneficiaries
            .iter()
            .map(|(&to, &w)| json!({ "member": to, "share": w }))
            .collect();
        let supporters: Vec<Value> = m
            .supporters_of
            .iter()
            .map(|&from| {
                json!({
                    "member": from,
                    "share": st.members.get(&from).and_then(|s| s.beneficiaries.get(&id)).copied().unwrap_or(0.0),
                })
            })
            .collect();
        out.insert("beneficiaries".into(), Value::Array(beneficiaries));
        out.insert("supporters".into(), Value::Array(supporters));
    }

    (Value::Object(out), pending, bond_owed)
}

pub fn param_key_str(k: ParamKey) -> &'static str {
    match k {
        ParamKey::RiskK => "RiskK",
        ParamKey::SealAmounts => "SealAmounts",
        ParamKey::BondFraction => "BondFraction",
        ParamKey::StakeDecay => "StakeDecay",
        ParamKey::SeedRate => "SeedRate",
        ParamKey::CoverHorizon => "CoverHorizon",
        ParamKey::FadeTerms => "FadeTerms",
        ParamKey::SeatFraction => "SeatFraction",
        ParamKey::StakeFraction => "StakeFraction",
        ParamKey::PassLife => "PassLife",
        ParamKey::CoverWindow => "CoverWindow",
    }
}

/// Every governed parameter, in the order `/params` serves them — the list a
/// wallet offers a `ParamChange` from, so a key missing here is a door the
/// ledger has and no member can reach.
pub const GOVERNED: [ParamKey; 11] = [
    ParamKey::RiskK,
    ParamKey::SealAmounts,
    ParamKey::BondFraction,
    ParamKey::StakeDecay,
    ParamKey::SeedRate,
    ParamKey::CoverHorizon,
    ParamKey::FadeTerms,
    ParamKey::SeatFraction,
    ParamKey::StakeFraction,
    ParamKey::PassLife,
    ParamKey::CoverWindow,
];

/// Where `k` sits in `GOVERNED`. The match is exhaustive, so a key added to
/// `ParamKey` does not compile until somebody places it here — and then in
/// the list, which `every_governed_key_is_served` holds to these positions.
pub const fn governed_position(k: ParamKey) -> usize {
    match k {
        ParamKey::RiskK => 0,
        ParamKey::SealAmounts => 1,
        ParamKey::BondFraction => 2,
        ParamKey::StakeDecay => 3,
        ParamKey::SeedRate => 4,
        ParamKey::CoverHorizon => 5,
        ParamKey::FadeTerms => 6,
        ParamKey::SeatFraction => 7,
        ParamKey::StakeFraction => 8,
        ParamKey::PassLife => 9,
        ParamKey::CoverWindow => 10,
    }
}

/// The governed parameters and the bond schedule. Chain metadata: they apply
/// identically to every member (§Standing), so there is nothing here an
/// identity would unlock, and the view takes no viewer.
pub fn params(st: &edet_state::State) -> Value {
    let p = &st.params;
    let governed: Vec<Value> = GOVERNED
        .into_iter()
        .map(|k| {
            let (min, max) = edet_state::params::Params::safe_range(k);
            json!({
                "key": param_key_str(k),
                "value": p.get(k),
                "min": min,
                "max": max,
                "last_amend_epoch": p.last_amend_epoch.get(&k).copied(),
            })
        })
        .collect();
    json!({
        "governed": governed,
        // No admission key of any kind, and none is coming: an account exists
        // as soon as a key signs. A client asking "can I join?" is asking a
        // question with one permanent answer, and what it should ask instead
        // is "what will this community carry for me", which is `/member/:id`'s
        // `capacity` and starts at zero for everybody.
        "v_base": p.v_base,
        "dust": p.dust,
        "stake_decay_per_epoch": {
            "num": p.decay_ratio().0,
            "den": p.decay_ratio().1,
        },
        // The same ratio as a figure a member can act on: the epochs an
        // unrenewed stake takes to halve, and what is left of it after a year.
        // At the genesis ratio that is about 138 epochs and a sixth, which a
        // community trading on a seasonal rhythm needs to see BEFORE it sizes
        // anything — an edge nobody renews between harvests keeps a sixth of
        // itself by the next one.
        "stake_half_life_epochs": decay_half_life(p.decay_ratio()),
        "stake_left_after_a_year": stake_left_after_a_year(p.decay_ratio()),
        "epoch_secs": edet_kernel::constants::EPOCH_SECS,
        // Epoch N begins this long after the N-th day (`kernel::constants::
        // epoch_at`), so a date read off an epoch is the day it ENDS on, never
        // earlier: the proposer's skew is spent after midnight.
        "epoch_offset_secs": edet_kernel::constants::EPOCH_OFFSET_SECS,
        "min_maturity_epochs": p.min_maturity_epochs,
        // How far past its acceptance a claim may mature and still be covered
        // — the governed horizon a wallet needs at the point of decision, since
        // a maturity beyond it books uncovered however much capacity carries.
        "cover_horizon_epochs": p.cover_horizon_epochs(),
        // The chain's term, genesis data, and how far ahead a part created now
        // is stamped: `ParamKey::FadeTerms` of the term, the window a listing
        // runs the part down over, so a vote moves new parts only.
        "lapse_epochs": p.lapse_epochs(),
        "fade_epochs": p.fade_epochs(),
        // A supporter's own debts falling due within this many epochs — a
        // third of the term — are paid from its receipts before any share
        // goes to a beneficiary.
        "direct_after_own_epochs": p.direct_after_own_epochs(),
        "gov_cooldown_epochs": p.gov_cooldown_epochs,
        "last_redenom_epoch": p.last_redenom_epoch,
        // Operation-bond schedule. Public chain metadata like everything
        // else in this view, and deliberately so: `bond_unit` is
        // `BondFraction * v_base`, both of which are ALREADY here, and the
        // allowance/release/forfeit counts are constitutional constants
        // every member is judged by identically. A client needs them to
        // explain what a write reserves BEFORE a member hits the ceiling,
        // which is the difference between a wallet that teaches the
        // mechanism and one that only reports `ET-BND-001` after the fact.
        //
        // The per-member POSITION (how much of the allowance this member has
        // left, what it has encumbered) is a different question and stays
        // behind `full_access` on `/member/:id` — how close someone is to
        // their write ceiling is as revealing as their debt.
        "bond_unit": p.bond_unit(),
        "bond_free_allowance": p.bond_free_allowance,
        "bond_release_epochs": p.bond_release_epochs,
        "bond_forfeit_epochs": p.bond_forfeit_epochs,
        // **What a row holds**, beside what a write reserves: `SeatFraction ×
        // v_base`, the flow one seat takes from its sponsor's reach for the
        // life of the row. A dial apart from the bond, so a vote on one moves
        // nothing the other prices, and a community seats `Σ seed / seat_unit`
        // rows (`/head`'s `seat_ceiling_rows`).
        "seat_unit": p.seat_unit(),
        // The seat unit as a share of `v_base`, the ratio in force (its range
        // is in `governed`).
        "seat_fraction": p.seat_fraction,
    })
}

/// The share of an unrenewed stake left after a year of epochs at `num/den`.
fn stake_left_after_a_year(ratio: (u64, u64)) -> f64 {
    let (num, den) = ratio;
    (num as f64 / den as f64).powi(365)
}

/// Epochs an unrenewed stake takes to halve under `num/den` per epoch.
fn decay_half_life(ratio: (u64, u64)) -> f64 {
    let (num, den) = ratio;
    let r = num as f64 / den as f64;
    if !(r > 0.0 && r < 1.0) {
        return f64::INFINITY;
    }
    (0.5f64).ln() / r.ln()
}

fn proposal_kind_view(st: &edet_state::State, k: &ProposalKind) -> Value {
    match k {
        ProposalKind::ParamChange { key, value } => {
            json!({ "type": "param_change", "key": param_key_str(*key), "value": value })
        }
        ProposalKind::Redenominate { num, den } => json!({ "type": "redenominate", "num": num, "den": den }),
        ProposalKind::Suspend { member } => json!({ "type": "suspend", "member": member }),
        ProposalKind::Unsuspend { member } => json!({ "type": "unsuspend", "member": member }),
        ProposalKind::ValidatorPower { member, power } => {
            json!({ "type": "validator_power", "member": member, "power": power })
        }
        // The beneficiary is the proposal's own author and the view says so
        // rather than leaving a client to know it: an amendment that named
        // somebody else would volunteer a member as a seed member, which is why
        // the kind carries no member field at all (§Governance).
        ProposalKind::SeedAmendment { amount } => json!({ "type": "seed_amendment", "amount": amount }),
        ProposalKind::OpenCorridor { partner_chain_id, partner_set, partner_height, partner_unit, forwarding } => {
            json!({
                "type": "open_corridor",
                "partner_chain_id": partner_chain_id,
                "partner_set": partner_set_view(partner_set),
                "partner_height": partner_height,
                "partner_unit": partner_unit,
                "forwarding": forwarding,
            })
        }
        // The sends still in flight are what enacting this would lose: said
        // on the vote, so it is read before it is assented.
        ProposalKind::CloseCorridor { partner_chain_id } => json!({
            "type": "close_corridor",
            "partner_chain_id": partner_chain_id,
            "sends_in_flight": st.corridors.get(partner_chain_id).map_or(0, |c| c.in_flight.len()),
        }),
        ProposalKind::RepointCorridor {
            partner_chain_id,
            new_chain_id,
            partner_set,
            partner_height,
            partner_unit,
            forwarding,
        } => {
            json!({
                "type": "repoint_corridor",
                "partner_chain_id": partner_chain_id,
                "new_chain_id": new_chain_id,
                "partner_set": partner_set_view(partner_set),
                "partner_height": partner_height,
                "partner_unit": partner_unit,
                "forwarding": forwarding,
            })
        }
        ProposalKind::CorridorRate { partner_chain_id, rate_ppb } => json!({
            "type": "corridor_rate",
            "partner_chain_id": partner_chain_id,
            "rate_ppb": rate_ppb,
        }),
        // The switch: whether this community forwards onward to the partner.
        ProposalKind::CorridorForwards { partner_chain_id, forwarding } => json!({
            "type": "corridor_forwards",
            "partner_chain_id": partner_chain_id,
            "forwarding": forwarding,
        }),
    }
}

/// **`GET /corridors`**: every corridor this ledger holds, by partner chain
/// id, as the node serves it (`corridor_row` each; the node pages a ledger
/// holding more than `CORRIDORS_PAGE` of them, `?after=<id>`). Public like
/// the views it lists, and a function of the ledger alone. `fingerprint` is
/// the recorded partner set's (`attest::set_fingerprint`), what an operator
/// compares with the one the partner publishes, `partner_height` the partner
/// height it was read at and `recorded_epoch` the epoch it was recorded or
/// last read again, which its trusting period (`k::CORRIDOR_TRUST_EPOCHS`)
/// counts from; `sends_in_flight` the sends
/// with no word yet from the partner; `next_mirror` the watermark of the
/// partner's line, the smallest of its numbers not handled, and
/// `handled_ahead` how many numbers past it are mirrored, forwarded or
/// refused already while it waits (the window, `k::CORRIDOR_WINDOW`);
/// `forwards_pending` the partner's numbers forwarded on and awaiting their
/// onward send's word; `forwarding` the dial, whether this community
/// forwards onward to the partner; `rate_ppb` what a mirror pays here per
/// minor unit the partner sent, in billionths (`corridor::RATE_ONE_PPB` is
/// one to one), with the partner's unit as recorded (`partner_unit`, its
/// `v_base` in its own minor units) and the partner height it was read at
/// (`unit_height`).
pub fn corridors(st: &edet_state::State) -> Value {
    Value::Array(st.corridors.iter().map(|(partner, c)| corridor_row(partner, c)).collect())
}

/// **The most corridors one page of `/corridors` lists**: a hub joined to
/// thousands of ledgers is read a page at a time, by partner id, from the one
/// a reader names (`?after=<id>`).
pub const CORRIDORS_PAGE: usize = 256;

/// One page of `corridors`: the rows whose partner id is past `after` (every
/// row where none is named), at most `limit` of them, in id order.
pub fn corridors_after(st: &edet_state::State, after: Option<&str>, limit: usize) -> Value {
    Value::Array(
        st.corridors
            .iter()
            .filter(|(partner, _)| after.is_none_or(|a| partner.as_str() > a))
            .take(limit)
            .map(|(partner, c)| corridor_row(partner, c))
            .collect(),
    )
}

/// One row of `corridors`, and the body of `GET /corridors/<partner>`.
pub fn corridor_row(partner: &str, c: &edet_state::types::Corridor) -> Value {
    use edet_state::types::CorridorStatus;
    json!({
        "partner": partner,
        "row": c.row,
        "status": match c.status {
            CorridorStatus::Open => "open",
            CorridorStatus::Closed => "closed",
        },
        "fingerprint": hex32(&edet_state::attest::set_fingerprint(&c.partner_set)),
        "partner_height": c.partner_height,
        "recorded_epoch": c.recorded_epoch,
        "next_send": c.next_send,
        "next_mirror": c.next_mirror,
        "handled_ahead": edet_state::corridor::handled_ahead(c),
        "forwards_pending": c.forwards.len(),
        "sends_in_flight": c.in_flight.len(),
        "forwarding": c.forwarding,
        "rate_ppb": c.rate_ppb,
        "partner_unit": c.partner_unit,
        "unit_height": c.unit_height,
    })
}

/// **`GET /corridor/unit`**: this chain's id and its `v_base` in its own minor
/// units, the body a partner's `CorridorPartnerUnit` reads
/// (`edet_state::corridor::UnitBody`, `UNIT_PATH`): one struct for the node
/// that serves it and the state that parses it. A function of the ledger
/// alone, so every validator serves the same bytes and a partner's evidence
/// pools them; public and anonymous like the validator set.
pub fn corridor_unit(st: &edet_state::State) -> edet_state::corridor::UnitBody {
    edet_state::corridor::UnitBody {
        chain_id: st.chain_id.clone(),
        v_base_minor: edet_state::state::State::to_minor(st.params.v_base),
    }
}

/// A partner's validator set as a vote carries it: each consensus key in hex
/// with its power.
fn partner_set_view(set: &[(edet_state::types::Key, u64)]) -> Vec<Value> {
    set.iter()
        .map(|(key, power)| json!({ "consensus_key": hex32(key), "power": power }))
        .collect()
}

/// Every proposal and who assented. Governance is public by design
/// (§Standing): proposals and who assented are what the community votes on in
/// the open, so the view takes no viewer.
pub fn proposals(st: &edet_state::State) -> Value {
    // The measure the ledger actually applies (§Governance): assent weight is the
    // share of the LIVE roll that has assented — every seed member's
    // declaration less the levy debt it has left unpaid past the franchise
    // terms (`State::live_seed_minor`, what `governance_mass` weighs on both
    // sides) — so what a member needs in order to read a proposal's progress
    // is that roll and the part of it behind this proposal. Summed off the
    // declarations instead, a hollow founder's assent read whole and the
    // wallet's progress passed a bar the ledger refused.
    //
    // It does NOT serve `active_members`. A client given that renders
    // `ceil(theta_adopt * active_members)` as "N assents needed" — a headcount
    // quorum, which is a rule this ledger does not implement.
    // A view that describes a mechanism the chain does not run is worse than
    // no view: it is read as a promise.
    let mut list: Vec<Value> = st
        .proposals
        .values()
        .map(|p| {
            let assented: u64 = p.assents.iter().fold(0u64, |s, &id| s.saturating_add(st.live_seed_minor(id)));
            let mut row = json!({
                "id": p.id,
                "author": p.author,
                "kind": proposal_kind_view(st, &p.kind),
                "assents": p.assents.iter().copied().collect::<Vec<_>>(),
                "assented_seed": edet_state::state::State::from_minor(assented),
                // The share of the seed THIS proposal needs, which is not one
                // number: whatever changes who orders the ledger takes two
                // thirds and everything else a half, read off state rather
                // than off the kind alone (`apply::adoption_threshold`). A
                // wallet told only `theta_adopt` shows a validator change as
                // adoptable at half the seed, which the ledger refuses.
                "threshold": edet_state::apply::adoption_threshold(st, p.author, &p.kind),
                "enacted": p.enacted,
            });
            // **A proposal the live roll carries only because seed members
            // fell silent waits** (`Proposal.waits_from`): the epoch its wait
            // started, on an open proposal and on an enacted one that waited,
            // whose record it is; and, while it waits, the epoch it takes
            // effect if the live roll still carries it then
            // (`apply::takes_effect_at`). Public like the rest of the row: the
            // wait is a fact about the roll, not an amount.
            if let (Some(from), Value::Object(o)) = (p.waits_from, &mut row) {
                o.insert("waits_from".into(), json!(from));
                if let Some(at) = edet_state::apply::takes_effect_at(st, p) {
                    o.insert("takes_effect_at".into(), json!(at));
                }
            }
            row
        })
        .collect();
    list.sort_by_key(|p| std::cmp::Reverse(p["id"].as_u64().unwrap_or(0)));
    json!({
        "proposals": list,
        "external_seed": edet_state::state::State::from_minor(st.live_external_minor()),
        "theta_adopt": st.params.theta_adopt,
    })
}

/// A party's inbox: the entries awaiting its signature, and those it signed or
/// opened that wait on others. The gate — who may read whose queue — is the
/// caller's, since only the caller knows who it authenticated.
pub fn pending_for(st: &edet_state::State, pool: &PendingPool, party: Party) -> Value {
    let entry_view = |digest: &[u8; 32], e: &PendingEntry| {
        json!({
            "digest": hex32(digest),
            "tx": serde_json::to_value(&e.tx).unwrap_or(Value::Null),
            // A co-signer's client needs these to reproduce the exact
            // digest it must sign — entries are keyed by digest, so a
            // co-sign carrying a different nonce/window would land in a
            // NEW entry instead of completing this one.
            "nonce": e.nonce,
            "not_after_epoch": e.not_after_epoch,
            "required": e.required,
            "min_sigs": e.min_sigs,
            "initiator": e.initiator,
            // Who opened it: the initiator, or the invited key whose first
            // purchase this is — what the inviter's inbox shows as "from".
            "opener": e.opener,
            "created_secs": e.created_secs,
            "signed_by": pool.signed_parties_of(st, e),
            // **The corridor a node opened this entry for**, `null` for one a
            // party opened: the partner chain, the number of its send the
            // mirror pays, the rate the mirror carries (`rate_ppb`, the
            // corridor's rate in force when the node opened it, which the
            // signature binds and the ledger holds it to, `ET-COR-014`), and
            // what the mirror pays the signer HERE at it, `amount_paid_minor`:
            // the partner's amount at that rate, floored to a minor unit
            // (`corridor::priced`). What a wallet reads to say "a payment from
            // another ledger awaits your signature" and to hold the entry to
            // its acceptance rule (the beneficiary is the signer; the amount is
            // the evidence body's `amount_minor` at the tx's `rate_ppb`, which
            // it recomputes and compares, and that rate is `/corridors`').
            "corridor": match &e.origin {
                Origin::Corridor { partner, n, amount_minor } => {
                    let rate = match &e.tx {
                        edet_state::Tx::CorridorMirror { rate_ppb, .. } => *rate_ppb,
                        _ => st.corridors.get(partner).map_or(0, |c| c.rate_ppb),
                    };
                    let paid = edet_state::corridor::priced(rate, *amount_minor);
                    json!({
                        "partner": partner,
                        "n": n,
                        "rate_ppb": rate,
                        "amount_paid_minor": u64::try_from(paid).unwrap_or(u64::MAX),
                    })
                }
                Origin::Party => Value::Null,
            },
        })
    };
    let (awaiting, mine) = pool.for_party(st, party);
    json!({
        "awaiting_me": awaiting.iter().map(|(d, e)| entry_view(d, e)).collect::<Vec<_>>(),
        "mine": mine.iter().map(|(d, e)| entry_view(d, e)).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use edet_state::types::{Party, ProposalKind};
    use edet_state::{apply, State, Tx};

    /// Three founding seed members with one validator among them (member 2),
    /// so member 1 reads member 0 as an authenticated bystander: neither the
    /// member nor a validator, the viewer every seal is for.
    fn community() -> State {
        let mut st = State::default();
        for i in 0..3u8 {
            st.add_seed_member(vec![[i + 1; 32]], 25_000.0).expect("founder");
        }
        st.set_consensus_key(2, [0xC2; 32]).expect("consensus key");
        st.set_genesis_validator(2, 1).expect("member 2 validates");
        st
    }

    /// **Every governed key is served**, so a wallet can offer a change to
    /// each. A list that leaves one out — `CoverHorizon` is the one a
    /// hand-written list of five omits — is a door the ledger has and no member
    /// can reach from the view.
    #[test]
    fn every_governed_key_is_served() {
        for (i, k) in GOVERNED.iter().enumerate() {
            assert_eq!(governed_position(*k), i, "{k:?} sits where its position says");
        }
        let served: Vec<String> = params(&State::default())["governed"]
            .as_array()
            .expect("a list")
            .iter()
            .map(|g| g["key"].as_str().expect("a key name").to_string())
            .collect();
        assert_eq!(served.len(), GOVERNED.len());
        assert!(served.iter().any(|k| k == "CoverHorizon"), "the horizon is governed: {served:?}");
    }

    /// **An open default is an amount like any other on the row**: major
    /// units, exact for the member and a validator, sealed for everybody
    /// else. Served as the raw minor-unit counter it reads a hundred times
    /// the figure, and exact to a bystander on a chain that seals amounts.
    #[test]
    fn reputation_is_served_in_major_units_and_sealed_like_every_amount() {
        let mut st = community();
        st.params.seal_amounts = 1.0;
        let owed = State::to_minor(700.0);
        let m = st.members.get_mut(&0).expect("member 0");
        m.rep.open_default = owed;
        m.rep.d_in_minor = owed;
        m.rep.d_out_minor = owed;
        let bucket = edet_kernel::bucket::pow2_bucket(700.0);
        assert_ne!(bucket, 700.0, "the fixture must be an amount the seal moves");

        for viewer in [Some(0u64), Some(2)] {
            let v = member(&st, 0, viewer);
            for field in ["open_default", "d_in", "d_out"] {
                assert_eq!(v[field].as_f64(), Some(700.0), "{field} exact for {viewer:?}: {v}");
            }
        }
        let bystander = member(&st, 0, Some(1));
        let (row, _) = member_row(&st, &st.members[&0], Some(1), &|id| Some(st.capacity_of(id)));
        for v in [&bystander, &row] {
            for field in ["open_default", "d_in", "d_out"] {
                assert_eq!(v[field].as_f64(), Some(bucket), "{field} sealed for a bystander: {v}");
            }
        }
    }

    /// **An award cap is an amount like the claim it bounds**: major units,
    /// exact for a party and a validator, sealed for a named arbiter who is
    /// neither. Served as the stored minor-unit figure it reads a hundred
    /// times the cap the parties agreed.
    #[test]
    fn an_award_cap_is_served_in_major_units_and_sealed_like_the_claim() {
        let mut st = community();
        st.params.seal_amounts = 1.0;
        let arbiter = st.new_account(vec![[0xA7; 32]]);
        let (key0, key1) = (st.members[&0].keys[0], st.members[&1].keys[0]);
        apply(
            &mut st,
            Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Member(0),
                amount: 700.0,
                maturity_epochs: 30,
                arb: Some(edet_state::types::ArbTermsWire {
                    arbiters: [arbiter].into_iter().collect(),
                    quorum: 1,
                    window_epochs: 30,
                    award_cap: 700.0,
                }),
                offline: None,
            },
            [5; 32],
            30,
            &[key0, key1],
            0,
        )
        .expect("an obligation with consented arbitration");
        let c = st.contracts.values().find(|c| c.arb.is_some()).expect("the contract").clone();
        let bucket = edet_kernel::bucket::pow2_bucket(700.0);
        assert_ne!(bucket, 700.0, "the fixture must be an amount the seal moves");

        for viewer in [0u64, 1, 2] {
            let v = contract_view(&c, &st, Some(viewer));
            assert_eq!(v["arb"]["award_cap"].as_f64(), Some(700.0), "exact for {viewer}: {v}");
        }
        let v = contract_view(&c, &st, Some(arbiter));
        assert_eq!(v["arb"]["award_cap"].as_f64(), Some(bucket), "sealed for the arbiter, like the claim: {v}");
        assert_eq!(v["outstanding"].as_f64(), Some(bucket));
    }

    /// **Each proposal carries the bar the ledger will hold it to.** A
    /// validator change takes two thirds of the seed and a parameter change a
    /// half; a view serving `theta_adopt` alone shows the first as adoptable
    /// at the second's bar.
    #[test]
    fn every_proposal_serves_the_threshold_the_ledger_applies_to_it() {
        let mut st = community();
        let kinds = [
            (0u64, ProposalKind::ParamChange { key: ParamKey::RiskK, value: 0.6 }),
            (1u64, ProposalKind::ValidatorPower { member: 2, power: 2 }),
        ];
        for (n, (author, kind)) in kinds.iter().enumerate() {
            let key = st.members[author].keys[0];
            apply(&mut st, Tx::Propose { author: *author, kind: kind.clone() }, [n as u8 + 1; 32], 30, &[key], 0)
                .expect("a founder may propose");
        }
        let v = proposals(&st);
        let rows = v["proposals"].as_array().expect("rows");
        assert_eq!(rows.len(), 2);
        let mut bars = Vec::new();
        for row in rows {
            let id = row["id"].as_u64().expect("an id");
            let want = edet_state::apply::adoption_threshold(&st, st.proposals[&id].author, &st.proposals[&id].kind);
            assert_eq!(row["threshold"].as_f64(), Some(want), "{row}");
            bars.push(want);
        }
        assert_ne!(bars[0], bars[1], "the two kinds are held to different bars, or this proves nothing");
    }

    /// **A newcomer's window is served on its row and its detail**: the
    /// member standing behind its first purchase and the window's last epoch
    /// to any authenticated viewer, what that member paid exact to the row,
    /// the member and a validator and sealed for a bystander, `null` once the
    /// first purchase has booked, and nothing at all to an anonymous caller.
    ///
    /// Mutation that bites: serve `up_to` exact to everybody; the bystander
    /// reads the seating's amount.
    #[test]
    fn a_newcomers_window_is_served_with_its_amount_sealed() {
        let mut st = community();
        st.params.seal_amounts = 1.0;
        let bystander = st.new_account(vec![[0xB1; 32]]);
        let fresh = [0xF1; 32];
        let key0 = st.members[&0].keys[0];
        apply(
            &mut st,
            Tx::Sale {
                seller: Party::Key(fresh),
                buyer: Party::Member(0),
                amount: 700.0,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            [6; 32],
            30,
            &[key0, fresh],
            0,
        )
        .expect("a seed member buys from a key with no row");
        let n = st.member_of_key(&fresh).expect("seated");
        let bucket = edet_kernel::bucket::pow2_bucket(700.0);
        assert_ne!(bucket, 700.0, "the fixture must be an amount the seal moves");
        let until = st.epoch + st.params.min_maturity_epochs;

        for viewer in [n, 0, 2] {
            let v = member(&st, n, Some(viewer));
            assert_eq!(v["stood"]["by"].as_u64(), Some(0), "{v}");
            assert_eq!(v["stood"]["until"].as_u64(), Some(until), "{v}");
            assert_eq!(v["stood"]["up_to"].as_f64(), Some(700.0), "exact for {viewer}: {v}");
        }
        let detail = member(&st, n, Some(bystander));
        let (row, _) = member_row(&st, &st.members[&n], Some(bystander), &|id| Some(st.capacity_of(id)));
        for v in [&detail, &row] {
            assert_eq!(v["stood"]["by"].as_u64(), Some(0), "{v}");
            assert_eq!(v["stood"]["up_to"].as_f64(), Some(bucket), "sealed for a bystander: {v}");
        }
        assert!(member(&st, n, None).get("stood").is_none(), "nothing to an anonymous caller");
        assert!(member(&st, 0, Some(0))["stood"].is_null(), "a ceremony's row stands behind nobody's window");
    }

    /// **The member standing behind a newcomer's first purchase reads the
    /// row as a party**: it owes the community what was covered if the
    /// newcomer does not pay, so the row's parties and figures are exact to it,
    /// as to the debtor and the creditor; a bystander reads it sealed, with no
    /// parties at all. An inviter is the creditor and was always served; a
    /// member that bought from the newcomer is neither, and was served the row
    /// as a stranger is (walked on the rig: its wallet listed nothing it stood
    /// behind).
    ///
    /// Mutation that bites: drop the guarantor from `contract_view`'s party
    /// test; member 0 reads no debtor, no guarantor and a sealed amount.
    #[test]
    fn the_member_standing_behind_a_first_purchase_reads_it_as_a_party() {
        let mut st = community();
        st.params.seal_amounts = 1.0;
        let bystander = st.new_account(vec![[0xB2; 32]]);
        let fresh = [0xF2; 32];
        let (key0, key1) = (st.members[&0].keys[0], st.members[&1].keys[0]);
        apply(
            &mut st,
            Tx::Sale {
                seller: Party::Key(fresh),
                buyer: Party::Member(0),
                amount: 700.0,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            [7; 32],
            30,
            &[key0, fresh],
            0,
        )
        .expect("a seed member buys from a key with no row");
        let n = st.member_of_key(&fresh).expect("seated");
        apply(
            &mut st,
            Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Member(n),
                amount: 300.0,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            [8; 32],
            30,
            &[fresh, key1],
            0,
        )
        .expect("the newcomer's first purchase");
        let c = st
            .contracts
            .values()
            .find(|c| c.guarantor == Some(0))
            .expect("member 0 stands behind it")
            .clone();
        assert_eq!((c.debtor, c.creditor), (n, 1));
        let bucket = edet_kernel::bucket::pow2_bucket(300.0);
        assert_ne!(bucket, 300.0, "the fixture must be an amount the seal moves");

        for viewer in [n, 1, 0, 2] {
            let v = contract_view(&c, &st, Some(viewer));
            assert_eq!(v["debtor"].as_u64(), Some(n), "{viewer}: {v}");
            assert_eq!(v["guarantor"].as_u64(), Some(0), "{viewer}: {v}");
            assert_eq!(v["original"].as_f64(), Some(300.0), "exact for {viewer}: {v}");
        }
        let v = contract_view(&c, &st, Some(bystander));
        assert!(v.get("debtor").is_none() && v.get("guarantor").is_none(), "no parties to a bystander: {v}");
        assert_eq!(v["original"].as_f64(), Some(bucket), "sealed for a bystander: {v}");
    }

    /// **`backing` is `State::backing`**, on the detail and on the row: the
    /// capacity still to draw plus the covered credit carried that the seed
    /// still stands behind. The advisory score compares debt against it, and
    /// against capacity alone it counts the covered debt twice.
    #[test]
    fn backing_is_what_the_ledger_says_stands_behind_a_member() {
        let mut st = community();
        let newcomer = st.new_account(vec![[9; 32]]);
        st.place_stake(0, newcomer, 5_000.0);
        let creditor_key = st.members[&1].keys[0];
        apply(
            &mut st,
            Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Member(newcomer),
                amount: 1_000.0,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            [7; 32],
            30,
            &[[9; 32], creditor_key],
            0,
        )
        .expect("the newcomer borrows");
        assert!(st.contracts.values().any(|c| c.debtor == newcomer && c.covered), "the probe needs covered debt");
        assert!(st.backing(newcomer) > st.capacity_of(newcomer), "and backing must differ from capacity");

        let detail = member(&st, newcomer, Some(newcomer));
        assert_eq!(detail["backing"].as_f64(), Some(st.backing(newcomer)), "{detail}");
        assert_eq!(detail["capacity"].as_f64(), Some(st.capacity_of(newcomer)));
        let (row, owed) = member_row(&st, &st.members[&newcomer], Some(newcomer), &|id| Some(st.capacity_of(id)));
        assert!(owed.is_none());
        assert_eq!(row["backing"].as_f64(), Some(st.backing(newcomer)), "{row}");

        // Sealed for a bystander exactly as capacity is: neither the member
        // nor a validator reads the bucket on a chain that seals amounts.
        st.params.seal_amounts = 1.0;
        let bystander = member(&st, newcomer, Some(1));
        let sealed = edet_kernel::bucket::pow2_bucket(st.backing(newcomer));
        assert_ne!(sealed, st.backing(newcomer), "the fixture must be an amount the seal moves");
        assert_eq!(bystander["backing"].as_f64(), Some(sealed), "{bystander}");
        assert_eq!(bystander["capacity"].as_f64(), Some(edet_kernel::bucket::pow2_bucket(st.capacity_of(newcomer))));

        // Anonymous callers are owed no cut, and are served none of it.
        let (anon, owed, _) = member_view(&st, newcomer, None, &|_| None, &|_| None);
        assert!(owed.is_none(), "nothing to compute for an anonymous caller");
        for field in ["capacity", "backing", "conferrable"] {
            assert!(anon.get(field).is_none(), "{field} served anonymously: {anon}");
        }
    }

    /// **A defaulter's served backing leaves out what a paid leg lifted**, on
    /// the detail, on the row and in the one pass a listing reads
    /// (`covered_carried`), each the state's own figure. A seed member of
    /// 1,000 sells 600 on its own arc; the buyer defaults and the seed
    /// member's balance pays its share at once: the piece keeps its hold and
    /// the seed stands behind none of it, so the 600 served before is 0.
    ///
    /// Mutation that bites: `covered_carried` summing the covered parts on its
    /// own again; the listing serves 600.
    #[test]
    fn a_defaulters_served_backing_leaves_out_what_a_paid_leg_lifted() {
        let mut st = State::default();
        st.params.stake_fraction = 1.0;
        st.params.lapse = false;
        let founder = st.add_seed_member(vec![[1; 32]], 1_000.0).expect("seed member");
        let viewer = st.new_account(vec![[2; 32]]);
        let buyer = st.new_account(vec![[3; 32]]);
        st.place_stake(founder, buyer, 600.0);
        st.begin_block(60);
        apply(
            &mut st,
            Tx::Sale {
                seller: Party::Member(founder),
                buyer: Party::Member(buyer),
                amount: 600.0,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            [7; 32],
            30,
            &[[1; 32], [3; 32]],
            60,
        )
        .expect("a covered purchase");
        let served = |st: &State| {
            let detail = member(st, buyer, Some(viewer));
            let (row, _) = member_row(st, &st.members[&buyer], Some(viewer), &|id| Some(st.capacity_of(id)));
            let listed = covered_carried(st).get(&buyer).copied().unwrap_or(0);
            (detail["backing"].as_f64(), row["backing"].as_f64(), listed)
        };
        assert_eq!(served(&st), (Some(600.0), Some(600.0), 60_000), "covered whole");
        while st.epoch < 31 {
            let next = st.epoch + 1;
            st.begin_block(st.epoch_start(next));
        }
        assert!(st.members[&buyer].rep.open_default > 0, "the buyer defaulted");
        assert_eq!(st.backing(buyer), 0.0, "the seed stands behind none of it");
        assert_eq!(served(&st), (Some(0.0), Some(0.0), 0), "and none of it is served");
    }

    /// **A member's detail reads its stakes and its rows off the indexes**,
    /// and answers the same as the walk a stale index leaves it: a decoded
    /// state carries neither index until a block rebuilds them. The walk read
    /// every stake on the ledger for each detail, 28 ms a read at four
    /// million.
    ///
    /// Mutation that bites: walk the stakes or the book whatever the index
    /// says, and the indexed read counts a walk.
    #[test]
    fn a_members_detail_reads_its_stakes_and_rows_off_the_indexes() {
        let mut st = State::default();
        st.params.stake_fraction = 1.0;
        let founder = st.add_seed_member(vec![[1; 32]], 1_000.0).expect("seed member");
        let other = st.add_seed_member(vec![[4; 32]], 1_000.0).expect("seed member");
        let buyer = st.new_account(vec![[3; 32]]);
        st.place_stake(other, buyer, 200.0);
        st.place_stake(founder, buyer, 600.0);
        st.begin_block(60);
        apply(
            &mut st,
            Tx::Sale {
                seller: Party::Member(founder),
                buyer: Party::Member(buyer),
                amount: 300.0,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            [7; 32],
            30,
            &[[1; 32], [3; 32]],
            60,
        )
        .expect("a covered purchase");
        assert!(st.edges.is_indexed() && st.contracts.is_indexed(), "both indexes kept by every write");

        WALKS.with(|w| w.set(0));
        let indexed = member(&st, buyer as u64, Some(buyer as u64));
        assert_eq!(WALKS.with(|w| w.get()), 0, "the indexed read walked nothing");
        let backers: Vec<u64> = indexed["backers"]
            .as_array()
            .expect("backers")
            .iter()
            .map(|b| b["member"].as_u64().expect("a member"))
            .collect();
        assert_eq!(backers, vec![founder as u64, other as u64], "every stake into it, in ascending backer");
        assert_eq!(indexed["owes"].as_array().map(Vec::len), Some(1), "the row it owes");

        let decoded: State =
            edet_state::codec::decode(&edet_state::codec::encode(&st).expect("encodes")).expect("decodes");
        assert!(!decoded.edges.is_indexed() && !decoded.contracts.is_indexed(), "a decoded state holds no index");
        let walked = member(&decoded, buyer as u64, Some(buyer as u64));
        assert_eq!(WALKS.with(|w| w.get()), 2, "a stale index walks the stakes and the book");
        assert_eq!(walked["backers"], indexed["backers"]);
        assert_eq!(walked["owes"], indexed["owes"]);
    }

    /// **A corridor row's own figures are exact to everybody, and the
    /// crossing is sealed like a domestic purchase**: on a chain that seals
    /// amounts, a bystander and an anonymous caller read the row's negative
    /// debt and debt exact, and the contract rows it is a party to and the
    /// stakes its payers placed on it under the ordinary policy, the edge
    /// unlisted and the amounts bucketed, while the other party and a
    /// validator read them exact. The listing carries the rate, the unit and
    /// the height it was read at.
    ///
    /// Mutations that bite: list the row's edges, or serve its backers, on
    /// `full_access` in `member_view`.
    #[test]
    fn a_corridor_rows_contract_rows_are_sealed_to_a_bystander_while_its_own_figures_stay_exact() {
        let mut st = community();
        let kind = ProposalKind::OpenCorridor {
            partner_chain_id: "edet-peer".into(),
            partner_set: vec![([7; 32], 1)],
            partner_height: 4,
            partner_unit: 250,
            forwarding: false,
        };
        let pid = st.next_proposal;
        apply(&mut st, Tx::Propose { author: 0, kind }, [1; 32], 30, &[[1; 32]], 0).expect("a founder proposes");
        for m in 0..3u64 {
            if !st.proposals[&pid].enacted {
                let key = st.members[&m].keys[0];
                apply(&mut st, Tx::Assent { member: m, proposal: pid }, [m as u8 + 2; 32], 30, &[key], 0)
                    .expect("a founder assents");
            }
        }
        let row = st.corridors["edet-peer"].row;
        // A purchase the row owes member 1, and a stake member 0 placed on it.
        let (key0, key1) = (st.members[&0].keys[0], st.members[&1].keys[0]);
        let sale = Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 700.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        };
        apply(&mut st, sale, [9; 32], 30, &[key0, key1], 0).expect("a purchase");
        let mut c = st
            .contracts
            .values()
            .find(|c| c.debtor == 0 && c.creditor == 1)
            .map(|c| (**c).clone())
            .expect("the row");
        let figure = State::to_minor(700.0);
        assert_eq!(c.outstanding, figure, "the fixture owes the whole purchase");
        c.debtor = row;
        st.contracts.insert(c.id, c.clone());
        let r = st.members.get_mut(&row).expect("the corridor row");
        (r.pos, r.debt_out) = (figure, figure);
        st.place_stake(0, row, 700.0);
        st.params.seal_amounts = 1.0;
        let bucket = edet_kernel::bucket::pow2_bucket(700.0);
        assert_ne!(bucket, 700.0, "the fixture must be an amount the seal moves");

        for viewer in [None, Some(0u64)] {
            let (v, _, _) = member_view(&st, row, viewer, &|_| None, &|_| None);
            assert_eq!(v["balance"].as_f64(), Some(700.0), "the row's own figures exact to {viewer:?}: {v}");
            assert_eq!(v["debt"].as_f64(), Some(700.0), "{v}");
            assert_eq!(v["corridor"], "edet-peer");
            assert!(v["owes"].as_array().expect("a list").is_empty(), "its purchase is not listed to {viewer:?}: {v}");
            match viewer {
                // Who backs whom is a member's to read, never an anonymous caller's.
                None => assert!(v.get("backers").is_none(), "{v}"),
                Some(_) => {
                    assert_eq!(
                        v["backers"][0]["amount"].as_f64(),
                        Some(bucket),
                        "a payer's stake sealed for {viewer:?}: {v}"
                    )
                }
            }
        }
        let sealed = contract_view(&c, &st, Some(0));
        assert_eq!(sealed["outstanding"].as_f64(), Some(bucket), "the contract row as any purchase's: {sealed}");
        assert!(sealed.get("debtor").is_none() && sealed.get("creditor").is_none(), "{sealed}");
        for viewer in [1u64, 2] {
            let (v, _, _) = member_view(&st, row, Some(viewer), &|_| None, &|_| None);
            let owes = v["owes"].as_array().expect("a list");
            assert_eq!(owes.len(), 1, "listed to the other party and a validator, {viewer}: {v}");
            assert_eq!(owes[0]["outstanding"].as_f64(), Some(700.0), "{v}");
        }
        let (v, _, _) = member_view(&st, row, Some(2), &|_| None, &|_| None);
        assert_eq!(v["backers"][0]["amount"].as_f64(), Some(700.0), "a validator reads the stake exact: {v}");

        let listed = corridors(&st);
        let entry = &listed[0];
        assert_eq!(
            (entry["rate_ppb"].as_u64(), entry["partner_unit"].as_u64(), entry["unit_height"].as_u64()),
            (Some(edet_state::corridor::RATE_ONE_PPB), Some(250), Some(4)),
            "{entry}"
        );
        let unit = corridor_unit(&st);
        assert_eq!((unit.chain_id, unit.v_base_minor), (st.chain_id.clone(), State::to_minor(st.params.v_base)));
    }
}
