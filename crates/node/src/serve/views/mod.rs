//! State views as JSON, shared by the HTTP handlers and the Tauri IPC
//! commands so both surfaces return identical shapes.
//!
//! **A view that reads the ledger is built on the generation's copy, off the
//! node lock** (`core::Generation`, `Node::read_base`): the HTTP handler takes
//! the copy the last commit published and the figures that move with every
//! block from the read side, with no node lock, and calls the `*_on` form here,
//! so a page of up to `MAX_VIEW_ITEMS` rows never holds the lock a commit
//! needs. The forms taking a `&NodeCore` are the same views for an in-process
//! caller holding it.

use serde_json::{json, Value};

use edet_state::types::{ContractStatus, MemberStatus, Owed};

use super::core::{NodeCore, ReadBase};
use super::Config;

// What a viewer may see is `edet_view::disclose`, called here and by anything
// else that must show a member what a member could read.
pub use edet_view::disclose::{
    contract_status_str, contract_view, member_address, member_address_bytes, param_key_str, status_str,
    PendingCapacity,
};
use edet_view::disclose::{seal_amount, viewer_is_validator};

mod corridor;
mod dry_run;
mod members;
mod pass;
mod pending;
mod proof;
#[cfg(test)]
mod tests;

pub(crate) use corridor::{corridor_lie, corridor_send_access};
pub use corridor::{
    corridor_mirror_on, corridor_mirrors_page_on, corridor_row_on, corridor_send_on, corridor_sends_on,
    corridor_sends_page_on, corridors_on, SENDS_PAGE_BYTES,
};
pub use dry_run::{
    check_tx, check_tx_begin, check_tx_prepare, tx_digest, tx_outcome, tx_outcome_on, Begun, Checked, DryRun,
    TxDigestReq, Verified, Verify,
};
pub use members::{
    contracts, contracts_on, member, member_detail, member_on, members, members_on, members_rows, whois, whois_on,
    MemberDetail, MembersRows,
};
pub use pass::{pass_draft, PassDraft, PassRefusal};
pub use pending::{pending, pending_by_key, pending_by_key_on, pending_on};
pub use proof::{proof_contract, proof_member};

/// Hard cap on how many entries any single view (`members`, `contracts`)
/// serializes into one response, and the default page size.
///
/// `/members` and `/contracts` would otherwise walk the ENTIRE replicated set
/// with no bound, so response cost would grow linearly with community size —
/// exactly the shape that gets worse as a deployment succeeds. A page is
/// priced as a page whichever listing it is (`http::read_cost`): `/members`
/// answers a max-flow per row it computes, `/contracts` reads each row's
/// creditor legs for its in-kind part.
pub const MAX_VIEW_ITEMS: usize = 500;

/// Which page of a listing the caller asked for.
///
/// A CURSOR rather than an offset, and the difference is not stylistic: rows
/// are seated and retired between two reads, so an offset walk over a moving
/// `BTreeMap` skips rows and repeats others. `after` is the last id the caller
/// already holds, and the next page starts strictly past it, so a row seated
/// behind the cursor is missed and nothing is ever served twice.
#[derive(Debug, Clone, Copy, Default, serde::Deserialize)]
pub struct Page {
    /// The last id already served. The page begins strictly after it.
    pub after: Option<u64>,
    /// How many rows to serve, clamped to `MAX_VIEW_ITEMS`.
    pub limit: Option<usize>,
}

impl Page {
    /// The first page, unbounded — what a caller who asked for nothing gets.
    pub fn first() -> Self {
        Page::default()
    }

    fn take(&self) -> usize {
        self.limit.unwrap_or(MAX_VIEW_ITEMS).clamp(1, MAX_VIEW_ITEMS)
    }

    /// The `BTreeMap` range this page covers.
    fn range(&self) -> (std::ops::Bound<u64>, std::ops::Bound<u64>) {
        use std::ops::Bound::{Excluded, Unbounded};
        (self.after.map(Excluded).unwrap_or(Unbounded), Unbounded)
    }
}

/// Wrap a page of rows in the listing envelope.
///
/// A bare array only for a caller who asked for no page and got everything —
/// the shape every existing consumer parses. Anything else carries the
/// envelope, with `next` present exactly when another page exists, so a client
/// can walk without guessing and a lying node cannot make it loop for ever by
/// omitting the field.
fn paged(key: &str, rows: Vec<Value>, total: usize, page: Page, next: Option<u64>) -> Value {
    if page.after.is_none() && next.is_none() && page.limit.is_none() {
        return Value::Array(rows);
    }
    let mut out = serde_json::Map::new();
    out.insert(key.to_string(), Value::Array(rows));
    out.insert("truncated".into(), json!(next.is_some()));
    out.insert("total".into(), json!(total));
    if let Some(n) = next {
        out.insert("next".into(), json!(n));
    }
    Value::Object(out)
}

/// Every read view takes a `viewer`, and most of them now act on it —
/// per-field visibility, `whois`'s gate, `pending`'s viewer-must-be-the-member
/// rule (the rulebook's endpoint table, `doc/rulebook.html`). A handful legitimately do not, and say so at the
/// `let _ = viewer` where they ignore it: what they return is public by
/// design, so there is nothing for an identity to unlock.
///
/// Some views DO consult it, and a shared explanation that claims otherwise is
/// exactly what goes stale unnoticed while three other comments point at it.
///
/// `head` is one of the public ones: chain height, epoch and commit count
/// are the same facts for everybody.
pub fn head(core: &NodeCore, viewer: Option<u64>) -> Value {
    head_on(&core.read_base(), viewer)
}

/// `head` on a read's base, off the node lock: it counts the seated rows, a
/// walk of the roll.
pub fn head_on(base: &ReadBase, viewer: Option<u64>) -> Value {
    let _ = viewer;
    let st = base.state();
    json!({
        "index": base.index,
        "height": base.height,
        "epoch": st.epoch,
        "committed": base.committed,
        // The state commitment at this height, so a client can ask two nodes
        // the same question and compare the answers AT A HEIGHT both reported
        // (every block changes it). That exposes a replica whose state
        // diverged, and never a node that reports the true commitment beside a
        // figure of its own: every other read is this node's word, which is why
        // a validator's node signs what it answers when asked (`crate::attest`)
        // and a wallet believes a figure only at more than a third of the
        // voting power (`ui/wallet/src/lib/attest.ts`).
        // Public by construction: it is in every block header, and it is a
        // hash over salted leaves, so it discloses no record.
        //
        // This is the cross-check, not yet the proof — `root::prove` produces
        // inclusion proofs against exactly this value, and serving them is the
        // remaining half.
        "app_hash": crate::block::hex32(&base.app_hash),
        // **The community's seat commitment against its seed** — the figure
        // an operator asks for when nobody can onboard. A row is a stock
        // priced by one SEAT unit of flow (`ParamKey::SeatFraction`, never
        // the bond unit, which prices writes) held on the seed's reach and
        // never released, so a community seats `Σ seed / seat unit` rows and
        // then nobody until a ceremony raises the seed: `seats` is how many
        // rows trades have seated, `seat_committed` what those seats hold on
        // the seed arcs, `seat_ceiling_rows` the seed over the seat unit, and
        // `seat_room_rows` what is left. Aggregate, and public for the reason
        // `members` on `/network` is.
        "seed": st.external_seed(),
        "seats": st.members.values().filter(|m| m.seat.is_some()).count(),
        "seat_committed": edet_state::State::from_minor(edet_kernel::flow::committed_total(&st.seat_committed)),
        "seat_ceiling_rows": seat_ceiling_rows(st),
        "seat_room_rows": seat_room_rows(st),
    })
}

/// How many rows the seed carries: `Σ seed` over the SEAT unit, in whole
/// rows — the ceiling `State::reserve_seat` reaches and then refuses at.
fn seat_ceiling_rows(st: &edet_state::State) -> u64 {
    let unit = st.seat_price_minor();
    if unit == 0 {
        return 0;
    }
    edet_state::State::to_minor(st.external_seed()) / unit
}

/// What is left of the ceiling: the rows the seat holds on the seed arcs
/// already take, counted in the same seat unit.
fn seat_room_rows(st: &edet_state::State) -> u64 {
    seat_ceiling_rows(st)
        .saturating_sub(edet_kernel::flow::committed_total(&st.seat_committed) / st.seat_price_minor().max(1))
}

#[cfg(test)]
thread_local! {
    /// Times `/network`'s seed headroom was computed: what a probe reads to
    /// say a read at one generation computes it once.
    pub(crate) static HEADROOM_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// `seed::headroom`, counted for a probe and nothing outside a test.
fn seed_headroom_of(st: &edet_state::State) -> f64 {
    #[cfg(test)]
    HEADROOM_READS.with(|r| r.set(r.get() + 1));
    edet_state::seed::headroom(st)
}

/// **`/network`'s sums over the roll and the book**, as this view serves them:
/// computed once per generation (`Generation::network_aggregates`), since each
/// walks the members or the contracts and `/network` is the read every wallet
/// makes of every declared node each poll, anonymously, at one token.
#[derive(Clone, Debug)]
pub struct NetworkAggregates {
    active_members: usize,
    covered_credit: f64,
    utilisation: f64,
    reserve: f64,
    live_external_seed: f64,
    seed_headroom: f64,
    uncovered_obligations: usize,
    contracts_paid: usize,
    contracts_cured: usize,
    members_in_default: usize,
    contracts_open: usize,
}

impl NetworkAggregates {
    /// The sums, read off `st`.
    ///
    /// **The covered total is what the seed stands behind**
    /// (`State::covered_minor`): the flow drawn through the seed arcs less
    /// what paid legs have lifted from them. A defaulted piece whose leg is
    /// paid keeps its hold, so the defaulter's standing stays consumed, and
    /// that hold is a claim owed to the seed member, no credit the community
    /// covers; `State::committed_total`, which counts it, is what the audit
    /// conserves and not what a member is told is covered.
    ///
    /// **An aggregate is sealed like a row, or it unseals the rows.** Every
    /// covered obligation commits exactly its covered part, and a leg's
    /// payment lifts exactly what it paid, so an exact covered total read on
    /// both sides of a block is a figure a row seals: the `/contracts` row
    /// rounds it to a power of two. This view is the same for
    /// every caller (the client compares it across nodes with no credential),
    /// so on a sealed chain it is sealed for all of them: the covered total is
    /// its power-of-two bucket, and `utilisation` is DERIVED FROM THAT BUCKET
    /// over the public seed, floored to a whole percent — never from the exact
    /// total, whose whole percent of a large seed is a finer step than the
    /// bucket (a hundredth of a 100,000 seed is 1,000, and differencing it
    /// across one block read a single trade to within that). So the ratio moves
    /// only where the bucket does. It reads 1.0 exactly when the ceiling binds
    /// and never before: below that it stops at 0.99, since a bucket rounds up
    /// and would otherwise read a ceiling half drawn as full. **The ceiling
    /// binds** when every seed arc is drawn to its declaration, less what is
    /// lifted from it: a lifted hold is room new cover may take again, so the
    /// exact ratio (`State::utilisation`) reads 1.0 only where no seed arc has
    /// any, and never above it (invariant 5).
    ///
    /// **The reserve is sealed the same way** (`State::recovered`): it moves
    /// by each receipt on a lent leg, by what is paid to a member that has
    /// left and by the balance a suspended member's exit gives up, so an
    /// exact reserve differenced across a block reads that payment or that
    /// balance, an amount its row seals (what it takes from a closed
    /// corridor's row is that row's balance, public already). On a sealed
    /// chain it is its power-of-two bucket.
    ///
    /// **The live roll is sealed too** (`State::live_external_minor`): the
    /// external seed less the lent part of every seed member's legs standing
    /// unpaid past the grace, so an exact figure beside the public external
    /// seed reads those rows' lent parts, which each row seals. Its bucket is
    /// never served above the external seed, a public figure it cannot exceed.
    ///
    /// **The seed headroom folds over every seed member's rows**
    /// (`seed::headroom`, through the live roll), and served per request it
    /// cost `/network` 0.95 ms at 5,000 seed members against 0.14 ms at 1,000.
    ///
    /// **The record counts contracts, and members in default.** One default
    /// is several rows: the creditor's remnant, a piece per seed member whose
    /// arc carried it, each of those members' legs and, carried, a row per
    /// holder; and a leg falls into default itself if its member leaves it
    /// unpaid. So what is in default is counted by debtor: the members whose
    /// open default (`Reputation::open_default`, their expired rows) is above
    /// dust, a corridor row among them as the member counts count it. A leg
    /// (a row naming its own debtor as its creditor) is a member's share of
    /// somebody's default, no contract between two members, so no figure
    /// counts it, paid at once (closed as it is written), open or unpaid.
    pub(crate) fn compute(st: &edet_state::State) -> NetworkAggregates {
        let covered_credit = seal_amount(st, st.covered_total());
        let reserve = seal_amount(st, edet_state::State::from_minor(st.recovered));
        let live_external_seed =
            seal_amount(st, edet_state::State::from_minor(st.live_external_minor())).min(st.external_seed());
        let utilisation = if st.params.seal_amounts >= 0.5 {
            let seed = st.external_seed();
            if st.utilisation() >= 1.0 {
                1.0
            } else if seed > 0.0 {
                ((covered_credit / seed * 100.0).floor() / 100.0).min(0.99)
            } else {
                0.0
            }
        } else {
            st.utilisation()
        };
        let live =
            |c: &&edet_state::types::Contract| matches!(c.status, ContractStatus::Active | ContractStatus::Expired);
        let contracts = || st.contracts.values().map(|c| &**c).filter(|c| c.debtor != c.creditor);
        let dust = st.params.dust_minor();
        NetworkAggregates {
            active_members: st.members.values().filter(|m| matches!(m.status, MemberStatus::Active)).count(),
            covered_credit,
            utilisation,
            reserve,
            live_external_seed,
            seed_headroom: seed_headroom_of(st),
            uncovered_obligations: contracts().filter(|c| !c.covered).filter(live).count(),
            contracts_paid: contracts()
                .filter(|c| matches!(c.status, ContractStatus::Settled | ContractStatus::Cured) && c.owed != Owed::Paid)
                .count(),
            contracts_cured: contracts()
                .filter(|c| matches!(c.status, ContractStatus::Cured) && c.owed != Owed::Paid)
                .count(),
            members_in_default: st.members.values().filter(|m| m.rep.open_default > dust).count(),
            contracts_open: contracts().filter(|c| matches!(c.status, ContractStatus::Active)).count(),
        }
    }

    #[cfg(test)]
    pub(crate) fn contracts_open(&self) -> usize {
        self.contracts_open
    }

    #[cfg(test)]
    pub(crate) fn seed_headroom(&self) -> f64 {
        self.seed_headroom
    }
}

pub fn network(core: &NodeCore, cfg: &Config, viewer: Option<u64>) -> Value {
    network_on(&core.read_base(), cfg, viewer)
}

/// `network` on a read's base, off the node lock, with the set its ledger
/// names for the next height (`replica::validator_set_of`).
pub fn network_on(base: &ReadBase, cfg: &Config, viewer: Option<u64>) -> Value {
    let st = base.state();
    let validator_set = crate::replica::validator_set_of(st);
    let validator_set = &validator_set[..];
    let sums = base.copy.network_aggregates();
    let mut out = json!({
        "index": base.index,
        // The set live at the head, not the genesis roll: governance seats
        // and removes validators.
        "n": st.validators.len(),
        "height": base.height,
        // **The height of the last block that wrote what a read serves** (one
        // carrying a transaction, or closing an epoch: what moves the
        // generation, `NodeCore::moved_at`), the head where this process
        // opened its store. `height` moves with every empty block, a block a
        // second on an idle chain; this moves only where `/members`,
        // `/contracts`, `/proposals`, `/params` and a member's detail can have
        // changed, so a wallet reads them only then
        // (`ui/wallet/src/lib/node.ts::pollActive`).
        "moved_at": base.moved_at,
        // **The lowest height this node still holds** (`Replica::
        // history_min_height`), what it serves a syncing peer from: the
        // margin's blocks below the head, pruned at each snapshot. A node
        // whose height is below the floor of every node it could sync from
        // cannot take the blocks it missed, and carries a state
        // (`export-snapshot`, `import-snapshot`); a wallet's Node screen says
        // so beside the gap (`ui/wallet/src/lib/nodeHost.ts::behindBy`).
        "history_floor": base.history_floor,
        // The digest a wallet signs is bound to the chain id, so a wallet
        // computing its own (`ui/wallet/src/lib/txdigest.ts`) reads it from here or
        // from its network declaration rather than guessing `DEV_CHAIN_ID`.
        "chain_id": st.chain_id,
        // **The protocol stamp this node speaks** (`codec::PROTOCOL_VERSION`):
        // the shape of the state and of what crosses a corridor, which a
        // home is stamped with and an upgrade moves. A wallet shows it beside
        // its own version.
        "protocol": edet_state::codec::PROTOCOL_VERSION,
        "epoch": st.epoch,
        "mempool": base.mempool,
        "members": st.members.len(),
        "active_members": sums.active_members,
        "epoch_secs": edet_kernel::constants::EPOCH_SECS,
        // Calendar day N begins this long after the N-th day (`kernel::
        // constants::epoch_at`), so a date read off an epoch is the day it
        // ENDS on, never earlier: the proposer's skew is spent after midnight.
        "epoch_offset_secs": edet_kernel::constants::EPOCH_OFFSET_SECS,
        // **The days the chain did not run** (`State::pauses`): each halt as
        // the first ledger epoch after it and the days paused IN ALL by then,
        // cumulative. Ledger epoch `e` falls on calendar day `e` plus the
        // `days` of the last entry at or before it (`State::calendar_epoch`),
        // what a wallet dates every maturity with (`lib/epoch.ts`). Public:
        // a halt is the chain's, and every block's time says it.
        "pauses": st.pauses.iter().map(|(&from_epoch, &days)| json!({ "from_epoch": from_epoch, "days": days })).collect::<Vec<_>>(),
        // **The chain this one was recovered from** (`engine_node::EdetRecovery`):
        // its id, the height and commitment of the certified state copied, and
        // the day the recovery is dated; `null` on a chain a ceremony founded.
        // Public like `pauses`: a halt and the recovery off it are the chain's.
        "recovered_from": cfg.recovered_from.as_ref().map(|r| json!({
            "chain_id": r.chain_id,
            "height": r.height,
            "app_hash": crate::block::hex32(&r.app_hash),
            "day": r.day,
        })),
        "min_maturity_epochs": st.params.min_maturity_epochs,
        // The cover horizon beside the maturity floor: the two bounds a
        // wallet needs at the point of decision, since a claim maturing past
        // the horizon books uncovered however much capacity carries it.
        "cover_horizon_epochs": st.params.cover_horizon_epochs(),
        // The chain's term, how far ahead a part created now is stamped (the
        // window a listing runs it down over), and how near a supporter's own
        // debts must fall due to be paid before its shares: what a wallet
        // needs to date a listing's run-down and to say where a receipt goes.
        "lapse_epochs": st.params.lapse_epochs(),
        "fade_epochs": st.params.fade_epochs(),
        "direct_after_own_epochs": st.params.direct_after_own_epochs(),
        "theta_adopt": st.params.theta_adopt,
        "dust": st.params.dust,
        "v_base": st.params.v_base,
        "validators": st.validators.keys().copied().collect::<Vec<_>>(),
        // The set a wallet checks attestations against (`crate::attest`), and
        // its fingerprint — what a network declaration and a pay QR carry
        // beside the chain id, so a wallet learns the set from somewhere no
        // node chooses and follows each change from there.
        "validator_set": validator_set.iter().map(|(k, p)| json!({ "key": crate::block::hex32(k), "power": p })).collect::<Vec<_>>(),
        "validator_set_fingerprint": crate::block::hex32(&crate::attest::set_fingerprint(validator_set)),
        // §Adoption's honest signals.
        //
        // There was a `declared_seed` here beside `external_seed`, and it was
        // an UPPER BOUND rather than a measure: a member whose own capacity came
        // from inside could declare against it, so the declared total inflated
        // geometrically — seed 100, twelve joiners, 204,900 — while what those
        // twelve could owe together stayed at 100. It is gone, and so is the
        // caveat, because the second kind of declaration is gone: every seed
        // arc is ceremony-seated now, so the roll and the seed are one figure.
        "seed_members": st.seed_members.len(),
        "external_seed": st.external_seed(),
        // **The roll the vote is counted in** (`State::live_external_minor`):
        // each seed member's declaration less the lent part of its own legs
        // left unpaid `LEVY_FRANCHISE_TERMS` terms past their dates. What an
        // assent weighs and the amendment rate read; cover, the seats and the
        // seats read `external_seed`. Sealed like the other
        // aggregates, and never above `external_seed`.
        "live_external_seed": sums.live_external_seed,
        // What is real and drawn: the flow actually carried through the
        // seed members, which every covered unit crosses exactly once, less
        // what paid legs have lifted from them: the covered credit the seed
        // stands behind (`NetworkAggregates::compute`).
        "covered_credit": sums.covered_credit,
        // What one more epoch of amendments may still admit (§Governance), so a
        // community planning a ceremony can see the bound before it drafts
        // one rather than after it is refused.
        "seed_headroom": sums.seed_headroom,
        // Pinned at 1.0 means the ceiling binds and credit is being rationed
        // first-come-first-served.
        "utilisation": sums.utilisation,
        // **The reserve** (`State::recovered`): negative debt nobody holds —
        // what seed members paid back on the legs the levy lent them, what
        // was paid to a member that has left, and the negative debt a
        // suspended member gave up as it left or a closed corridor's row
        // held. At each boundary it first
        // repays the holders a levy took from, by tally; what nobody is owed
        // back then lends the legs that fall due, before any holder is
        // touched. No other use. Sealed like the other aggregates: its bucket
        // on a sealed chain, for every caller.
        "reserve": sums.reserve,
        // The refusal count: live obligations that fell to the uncovered tier,
        // a leg not among them (it names no creditor to bear it). Derived
        // rather than counted, so it cannot drift from the book — and it is
        // the figure that tells a seed member their seed is small, where
        // utilisation only tells them it is full.
        "uncovered_obligations": sums.uncovered_obligations,
        // **The ledger's own record, as counts and nothing finer.** What the
        // community has seen come good and what stands unpaid, for a member
        // deciding how far to trust a ledger they have watched nobody use.
        // Counts only: a pair's debts are the pair's, and this names no
        // party. Closed rows leave after their retention window, so the
        // paid figure is recent by construction, never the ledger's whole
        // history; and a purchase paid in full from negative debt left a
        // record, not a debt that came good, so records are not counted.
        // `contracts_cured` is how many of the paid fell due unpaid first: a
        // default is not the end of a debt, and a count of defaults read
        // without the cures beside it reads as one. What stands unpaid is
        // `members_in_default`, members and not rows, since one default is
        // several rows; and no figure counts a leg (`NetworkAggregates::
        // compute`).
        "contracts_paid": sums.contracts_paid,
        "contracts_cured": sums.contracts_cured,
        "members_in_default": sums.members_in_default,
        "contracts_open": sums.contracts_open,
        "state_hash": crate::block::hex32(&base.app_hash),
    });
    // **This operator's gossip peers, to a validator alone.** They are the
    // other validators' client URLs as this operator configured them: a
    // deployment's topology, which no member needs — a wallet takes the nodes
    // of a network and the set it checks them against from its own
    // declaration, never from a node (`ui/wallet/src/lib/networks.ts`), since
    // a list a node hands out may name its confederates. A validator, which
    // runs one of them, is served it, sealed to its key as every signed read
    // is; an anonymous caller and a member are not.
    if viewer_is_validator(st, viewer) {
        out["peers"] = json!(cfg.peers);
        // **Peers the firewall let through to the consensus port**, neither a
        // validator the ledger names nor a configured peer
        // (`engine_halt::unlisted_peers`, zero where no engine runs): it says
        // the boundary that keeps a sealed chain's blocks private leaks, which
        // is the operator's to fix and nobody else's to learn.
        out["unlisted_peers"] = json!(base.unlisted_peers);
    }
    out
}

/// **The validator set a corridor partner records for this chain**, as
/// `GET /network/validators` serves it: the chain id and every validator the
/// ledger names a consensus key for, each with its power, sorted by consensus
/// key, and nothing else.
///
/// A second view beside `/network` and not a field of it, for two reasons that
/// each decide it. `/network` carries what is one node's own (its index, its
/// mempool, its height, a validator's peers), so two validators serve two
/// different bodies, and a partner counts a set update only when more than two
/// thirds of the recorded power attested THE SAME BYTES
/// (`edet_state::corridor::verify_evidence_at`): the body here is a function of
/// the ledger and of nothing a node holds beside it. And `/network` grows with
/// the days the chain paused (`pauses`, an entry for each halt), so it has no
/// bound the transaction size cap (`block::MAX_TX_BYTES`) could be set under,
/// where this one is about ninety bytes a validator.
///
/// The names are the ones the state reads (`edet_state::corridor`): the same
/// `consensus_key` and `power` a vote carries (`disclose::partner_set_view`).
/// Public and anonymous: the set is what every certificate is verified
/// against.
pub fn network_validators_on(st: &edet_state::State) -> Value {
    let mut set: Vec<(edet_state::types::Key, u64)> = st
        .validators
        .iter()
        .filter_map(|(id, &power)| Some((st.members.get(id)?.consensus_key?, power)))
        .collect();
    set.sort_by_key(|&(key, _)| key);
    json!({
        "chain_id": st.chain_id,
        "validators": set
            .iter()
            .map(|(key, power)| json!({ "consensus_key": crate::block::hex32(key), "power": power }))
            .collect::<Vec<_>>(),
    })
}

pub fn params(core: &NodeCore, viewer: Option<u64>) -> Value {
    params_on(core.read_base().state(), viewer)
}

/// `params` on `st`, with no lock held.
pub fn params_on(st: &edet_state::State, viewer: Option<u64>) -> Value {
    let _ = viewer; // Chain metadata: the governed parameters and the bond
                    // schedule apply identically to every member (§Standing), so
                    // there is nothing here an identity would unlock.
    edet_view::disclose::params(st)
}

pub fn proposals(core: &NodeCore, viewer: Option<u64>) -> Value {
    proposals_on(core.read_base().state(), viewer)
}

/// `proposals` on `st`, with no lock held: every proposal the ledger keeps.
pub fn proposals_on(st: &edet_state::State, viewer: Option<u64>) -> Value {
    let _ = viewer; // Governance is public by design (§Standing): proposals and who
                    // assented are what the community votes on in the open.
    edet_view::disclose::proposals(st)
}

fn hex_bytes(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn unhex20(s: &str) -> Option<[u8; 20]> {
    if s.len() != 40 {
        return None;
    }
    let mut out = [0u8; 20];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(out)
}
