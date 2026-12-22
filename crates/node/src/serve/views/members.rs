//! The member and contract views: the pages of members and contracts, one member's detail,
//! and the lookup of a member by name or address.

use serde_json::{json, Value};

use edet_state::count::Figures;
use edet_state::types::MemberStatus;
use edet_view::disclose::{fill_detail, fill_row, visible_amount};

use crate::serve::core::{Generation, NodeCore, ReadBase, ReadSide, MAX_COLD_CAPACITY_PER_READ};

use super::{contract_view, member_address, paged, unhex20, Page, PendingCapacity};

/// A page of `/members`, for an in-process caller: the same read the HTTP
/// handler serves (`members_on`), banking what it computes the same way.
pub fn members(core: &NodeCore, viewer: Option<u64>, page: Page) -> Value {
    members_on(&core.read_base(), viewer, page)
}

/// A page of `/members`, built on the generation's copy with no lock held.
///
/// Each row is `edet_view::disclose::member_row_with`, which applies the
/// per-viewer rules; what is decided here is the page and what its capacities
/// cost. One page, in ascending id order: `members` is a `BTreeMap`, so
/// `range` already yields that order — the page is a window on it rather than
/// a different sort, which is what keeps it deterministic across replicas.
///
/// **Capacity is a max-flow per member, and this view serves up to 500 of
/// them.** Three things bound what that costs. An ANONYMOUS caller gets no
/// capacity at all: it is a risk signal, gated like the others on being
/// authenticated (`reputation_visible`); a member's wallet signs every read,
/// so nothing a member does is affected, while an unauthenticated flood costs
/// no query whatever. What a read at this generation already computed is
/// answered from the copy (`Generation::capacities_cached`). And a read
/// computes at most `MAX_COLD_CAPACITY_PER_READ` more, on the copy, banking
/// them for the next: what it cannot pay for is OMITTED rather than invented,
/// and the caller is charged for a page whatever it spent (`http::read_cost`).
///
/// `backing` beside each capacity adds back the covered credit the member
/// carries that the seed still stands behind, which is a sum over the book
/// rather than a cut: one pass per generation (`Generation::covered_carried`),
/// for every row of every page, and only for a viewer who is served it.
pub fn members_on(base: &ReadBase, viewer: Option<u64>, page: Page) -> Value {
    members_rows(base, viewer, page).finish(&base.copy)
}

/// **A page of `/members` with its rows built and its cold cuts still owed**:
/// the first half of `members_on`, so the HTTP handler can run the second
/// (`finish`, the max-flows) under a permit on a blocking thread
/// (`Node::heavy_permit`) and skip both where the page owes none.
pub struct MembersRows {
    out: Vec<Value>,
    pending: Vec<PendingCapacity>,
    total: usize,
    page: Page,
}

/// The rows of a page of `/members` on the generation's copy, no cut computed.
pub fn members_rows(base: &ReadBase, viewer: Option<u64>, page: Page) -> MembersRows {
    let copy = &base.copy;
    let st = copy.state();
    let total = st.members.len();
    let window = || st.members.range(page.range()).take(page.take());
    let (carried, cached) = match viewer {
        Some(_) => (copy.covered_carried(), copy.capacities_cached(window().map(|(&id, _)| id))),
        None => (Default::default(), Default::default()),
    };
    let mut pending: Vec<PendingCapacity> = Vec::new();
    let out: Vec<Value> = window()
        .map(|(_, m)| {
            #[cfg(test)]
            crate::serve::driver::lock_probe::row();
            let (row, owed) =
                edet_view::disclose::member_row_with(st, m, viewer, &|id| cached.get(&id).copied(), &|id| {
                    carried.get(&id).copied().unwrap_or(0)
                });
            pending.extend(owed);
            row
        })
        .collect();
    pending.truncate(MAX_COLD_CAPACITY_PER_READ);
    MembersRows { out, pending, total, page }
}

impl MembersRows {
    /// Whether the page still owes a max-flow: the work a permit bounds.
    pub fn owes_cuts(&self) -> bool {
        !self.pending.is_empty()
    }

    /// The cuts this read still owes, as many as its budget pays for, patched
    /// in sealed the way every other amount on the row is. A row the budget
    /// did not reach stays ABSENT: not known for this read, never zero.
    /// `copy` is the generation the rows were built on.
    pub fn finish(self, copy: &Generation) -> Value {
        let MembersRows { mut out, pending, total, page } = self;
        let st = copy.state();
        for p in &pending {
            let raw = copy.capacity(p.id);
            if let Some(Value::Object(entry)) = out.iter_mut().find(|r| r["id"].as_u64() == Some(p.id)) {
                fill_row(entry, p, raw, &|x, party| visible_amount(st, x, party));
            }
        }
        out.sort_by_key(|m| m["id"].as_u64().unwrap_or(0));
        // `next` is the last id SERVED, and it is present exactly when another row
        // exists past it — asked of the map rather than inferred from the page
        // being full, so a page that ends on the last row says so instead of
        // sending the caller round once more.
        let last = out.last().and_then(|m| m["id"].as_u64());
        let next = last.filter(|&id| {
            st.members
                .range((std::ops::Bound::Excluded(id), std::ops::Bound::Unbounded))
                .next()
                .is_some()
        });
        paged("members", out, total, page, next)
    }
}

/// One member's detail, for an in-process caller: the same read the HTTP
/// handler serves (`member_on`), banking its cut the same way.
pub fn member(core: &NodeCore, id: u64, viewer: Option<u64>) -> Value {
    member_on(&core.read_base(), id, viewer)
}

/// One member's detail, built on the generation's copy with no lock held.
/// The detail's `capacity`, `backing` and `conferrable` are one cut, answered
/// from the copy when a read at this generation computed it and otherwise
/// computed on the copy and banked — and an anonymous caller is owed nothing
/// and served none of them, as on the list (`edet_view::disclose::member_view`).
/// The operation-bond block a member and a validator read is banked the same
/// way (`Generation::operation_bond`).
pub fn member_on(base: &ReadBase, id: u64, viewer: Option<u64>) -> Value {
    member_detail(base, id, viewer).finish(&base.copy)
}

/// **One member's detail with its cut still owed**: the first half of
/// `member_on`, as `MembersRows` is of `members_on`.
pub struct MemberDetail {
    value: Value,
    owed: Option<PendingCapacity>,
    /// The member whose operation-bond block the detail still owes: graph
    /// searches, computed where the cut is.
    bond_owed: Option<u64>,
    /// For the member's own read: its count's figures, and whether it may
    /// originate, which the ceiling `finish` adds is read off.
    own_count: Option<(u64, Figures, bool)>,
}

/// The detail on the generation's copy, the cut and the operation-bond block
/// answered only from what a read at this generation already computed.
pub fn member_detail(base: &ReadBase, id: u64, viewer: Option<u64>) -> MemberDetail {
    let copy = &base.copy;
    let st = copy.state();
    let (value, owed, bond_owed) =
        edet_view::disclose::member_view(st, id, viewer, &|id| copy.capacity_cached(id), &|id| {
            copy.operation_bond_cached(id)
        });
    let own_count = st
        .members
        .get(&id)
        .filter(|m| viewer == Some(id) && m.corridor.is_none())
        .map(|m| (id, Figures::of(st, &m.count), m.status == MemberStatus::Active));
    MemberDetail { value, owed, bond_owed, own_count }
}

impl MemberDetail {
    /// Whether the detail still owes a max-flow or a graph search: the work a
    /// permit bounds.
    pub fn owes_cut(&self) -> bool {
        self.owed.is_some() || self.bond_owed.is_some()
    }

    /// The detail with its cut computed on `copy` and banked there, and, on
    /// the member's own read, its count's ceiling beside the other figures:
    /// the one a pass read now would state (`Figures::ceiling` of the raw cut,
    /// none for a member that may not originate).
    pub fn finish(self, copy: &Generation) -> Value {
        let MemberDetail { mut value, owed, bond_owed, own_count } = self;
        if let (Some(p), Value::Object(entry)) = (owed, &mut value) {
            let raw = copy.capacity(p.id);
            fill_detail(entry, &p, raw, &|x, party| visible_amount(copy.state(), x, party));
        }
        if let (Some(id), Value::Object(entry)) = (bond_owed, &mut value) {
            entry.insert("operation_bond".into(), copy.operation_bond(id));
        }
        if let (Some((id, figures, active)), Some(Value::Object(count))) = (own_count, value.get_mut("count")) {
            let capacity = if active { copy.capacity_minor(id) } else { 0 };
            count.insert("ceiling".into(), json!(figures.ceiling(capacity)));
        }
        value
    }
}

/// A page of `/contracts`, for an in-process caller (`contracts_on`).
pub fn contracts(core: &NodeCore, viewer: Option<u64>, page: Page) -> Value {
    contracts_on(core.read_base().state(), viewer, page)
}

/// A page of `/contracts` on `st`, the generation's copy for the HTTP handler,
/// with no lock held: each row reads its creditor's legs for the in-kind part
/// (`edet_state::in_kind_part`), so a page of `MAX_VIEW_ITEMS` rows is priced
/// as a page (`http::read_cost`) and never built under the lock a commit
/// needs.
pub fn contracts_on(st: &edet_state::State, viewer: Option<u64>, page: Page) -> Value {
    let total = st.contracts.len();
    // See `members_on`' matching comment — a window on the `BTreeMap`'s
    // natural ascending-id order, never a different sort.
    let mut v: Vec<Value> = st
        .contracts
        .range(page.range())
        .take(page.take())
        .map(|(_, c)| {
            #[cfg(test)]
            crate::serve::driver::lock_probe::row();
            contract_view(c, st, viewer)
        })
        .collect();
    v.sort_by_key(|c| c["id"].as_u64().unwrap_or(0));
    let last = v.last().and_then(|c| c["id"].as_u64());
    let next = last.filter(|&id| {
        st.contracts
            .range((std::ops::Bound::Excluded(id), std::ops::Bound::Unbounded))
            .next()
            .is_some()
    });
    paged("contracts", v, total, page, next)
}

/// Reverse lookup: who is this? Accepts either an Ed25519 public key
/// (64 hex — the restore-from-recovery-phrase flow) or a wallet address
/// (0x + 40 hex — the "pay this address" flow: manual entry or QR scan).
///
/// Gated (the rulebook's endpoint table): the caller must **already hold the
/// address/pubkey they're asking about**, or be that member, or a validator —
/// an anonymous scan-and-resolve of an arbitrary address is exactly the
/// de-anonymization primitive §Model flags.
///
/// The thing being refused is the ANONYMOUS scan. The first clause — the
/// viewer already holds the needle — is what every ordinary payment depends
/// on: you are handed an address (typed, or scanned off a QR), and turning
/// it into a member id is the whole point of having been given it. That
/// clause went unimplemented, leaving only "be that member, or a validator",
/// and the consequence was not subtle: `AddressInput` resolves the
/// counterparty for every purchase, vouch and admission, so a member who was
/// not a validator could not transact with anyone. It survived because
/// `dev_genesis` seats every founder as a validator, so no harness could tell
/// the difference. `just e2e` now walks the journey as a real admitted
/// ordinary member and asserts `is_validator == false` before it proves
/// anything, precisely so this class of break cannot hide again.
///
/// "Already holds it" is not provable — presenting an address in the request
/// IS holding it, and no signature can distinguish an address you were given
/// from one you guessed. So the implementable reading is the one the threat
/// model actually cares about: require an authenticated member, and refuse
/// the anonymous caller. Enumeration is bounded by having to know a 160-bit
/// address up front, and by `read_rate_limit` on top.
///
/// **What the gate buys depends on the needle.** For a KEY it is the mapping
/// itself: `/members` serves keys to an authenticated viewer only, so an
/// anonymous key lookup would answer what the list withholds — and a refusal
/// for a key that names a row beside an answer for one that names none would
/// say the same bit. So an anonymous caller asking a key is answered as for a
/// key nobody holds, whatever the ledger holds: `{"member": null, "address":
/// ...}`, the address the key derives here, read before any row is. That
/// hides a key a member rotated to and no more: the key a row was seated with
/// derives the row's address, which `/members` serves to anybody. For an ADDRESS
/// it is a price and nothing more: the endpoint table makes "member existence,
/// `id`, `address`, `status`" visible to EVERYONE, anonymously included, and
/// `/members` serves that mapping to anybody by cursor (`Page`), up to
/// `MAX_VIEW_ITEMS` rows a page at `MAX_COLD_CAPACITY_PER_READ` tokens of the
/// read budget each. So an anonymous resolver walks the list, a page per 500
/// members at eight tokens, where a member pays one read at one. Nothing here
/// discloses to a member what the list does not. The de-anonymization §Model
/// warns about is the composition with financial and relationship fields, and
/// those stay gated where they are, on `full_access`.
///
/// A needle that resolves to no member returns `{"member": null}` for any
/// viewer, anonymous included — that discloses nothing about a real member,
/// and it is what lets a newly created identity poll for its own admission.
/// **A KEY that resolves to no member is answered with the address it will be
/// given here** (`{"member": null, "address": ...}`, `State::address_of` of
/// this chain's id and the key): a function of the needle and the chain id
/// alone, so it discloses nothing either, and a newcomer's wallet shows the
/// address its first trade seats before there is a row to read it from.
///
/// **A key resolves to the account it names, whether it signs or a guardian
/// rotation retired it** (`State::member_of_key`): a retired key still names
/// its account for good and can never be seated again, so a code or a contact
/// carrying it reaches the account and nobody else. An address resolves to
/// the row it was given when that row was seated (`Member.address`).
pub fn whois(core: &NodeCore, needle: &str, viewer: Option<u64>) -> Value {
    whois_on(&core.reads, &core.replica.state, needle, viewer)
}

/// `whois` with no node lock, on `st`, the ledger as published, and the read
/// side's address index.
pub fn whois_on(reads: &ReadSide, st: &edet_state::State, needle: &str, viewer: Option<u64>) -> Value {
    // An anonymous caller asking a KEY learns the function of the needle and
    // the chain id, and nothing the ledger holds about it.
    if viewer.is_none() {
        if let Some(key) = crate::block::unhex32(needle.strip_prefix("0x").unwrap_or(needle)) {
            let derived = edet_view::disclose::key_address_bytes(&st.chain_id, &key);
            return json!({ "member": null, "address": edet_view::disclose::address_hex(&derived) });
        }
    }
    match resolve_needle(reads, st, needle) {
        // `viewer` is `Some` only for an authenticated member: the extractor
        // mints it from a verified signed credential, never from
        // an unverified claim.
        Some(Ok((id, addr))) if viewer.is_some() => {
            json!({ "member": id, "address": addr })
        }
        Some(Ok(_)) => json!({ "error": "forbidden: sign in as a member to resolve an address" }),
        Some(Err(fresh)) => json!({ "member": null, "address": fresh }),
        // Deliberately distinguishable from the refusal above, and the review's
        // Low finding on that is declined rather than overlooked. Collapsing
        // the two shapes closes an oracle that discloses nothing `/members`
        // does not already publish to an anonymous caller (id, address,
        // status), and it breaks the one path that has no alternative: a
        // newly created identity polling whether its own admission has
        // landed yet is, by construction, not a member, so it reads exactly
        // this reply — `ui/wallet/scripts/e2e-first-contact.mjs` gates that journey.
        // Enumeration still costs a 160-bit address up front plus
        // `read_rate_limit`.
        None => json!({ "member": null }),
    }
}

/// **Who a needle names**: `Ok` with the member and its address where it
/// names a row, `Err` with the address a KEY with no row will be given here,
/// `None` for an address no row holds and for anything else. The address path
/// resolves through the read side's cached address index (O(1) amortized, built
/// from the addresses rows were given when they were seated); the key path
/// through `State::member_of_key`'s indexed `key_index`, which names a key's
/// account whether the key signs or was retired.
fn resolve_needle(reads: &ReadSide, st: &edet_state::State, needle: &str) -> Option<Result<(u64, String), String>> {
    let clean = needle.strip_prefix("0x").unwrap_or(needle);
    if let Some(addr) = unhex20(clean) {
        let id = reads.resolve_address(st, &addr)?;
        let m = st.members.get(&id)?;
        return Some(Ok((id, member_address(m)?)));
    }
    let key = crate::block::unhex32(clean)?;
    let Some(id) = st.member_of_key(&key) else {
        return Some(Err(edet_view::disclose::address_hex(&edet_view::disclose::key_address_bytes(
            &st.chain_id,
            &key,
        ))));
    };
    let m = st.members.get(&id)?;
    Some(Ok((id, member_address(m)?)))
}
