//! The pending-signature pool as a view.

use serde_json::{json, Value};

use edet_state::types::Party;
use edet_view::disclose::viewer_is_validator;

use crate::serve::core::{NodeCore, ReadSide};

/// Multi-party proposals involving `member`: awaiting their signature vs
/// theirs-awaiting-others. Gated (the rulebook's endpoint table): the path parameter alone
/// is not trust-worthy — a full pending `tx` payload (itself potentially a
/// `Sale` carrying amounts and counterparties) must only reach the
/// authenticated `member` it belongs to, or a validator (the validator carve-out:
/// validators may need visibility into stuck multi-sig proposals for
/// arbitration).
pub fn pending(core: &NodeCore, member: u64, viewer: Option<u64>) -> Value {
    pending_on(&core.reads, &core.replica.state, member, viewer)
}

/// `pending` with no node lock: `st` is the ledger as published (`ReadBase`),
/// and the pool is the read side's.
pub fn pending_on(reads: &ReadSide, st: &edet_state::State, member: u64, viewer: Option<u64>) -> Value {
    if viewer != Some(member) && !viewer_is_validator(st, viewer) {
        return json!({ "error": "forbidden: pending queue is visible only to the member or a validator" });
    }
    pending_for(reads, st, Party::Member(member))
}

/// The same queue for a caller who is only a KEY — a device whose first trade
/// has not been assembled yet, so the ledger has no member to name it by
/// (a trade seats the row that names it).
///
/// Gated identically, and the gate is the only thing that can be: the caller
/// must have proved possession of exactly this key. There is no id to compare
/// against, so `ViewerParty` doing the proof IS the authorisation, and a
/// validator's carve-out is kept for the same reason it exists on the member
/// form — a stuck multi-party proposal has to be visible to someone.
pub fn pending_by_key(core: &NodeCore, key: edet_state::types::Key, viewer: Option<Party>) -> Value {
    pending_by_key_on(&core.reads, &core.replica.state, key, viewer)
}

/// `pending_by_key` with no node lock, as `pending_on`.
pub fn pending_by_key_on(
    reads: &ReadSide,
    st: &edet_state::State,
    key: edet_state::types::Key,
    viewer: Option<Party>,
) -> Value {
    let is_validator = matches!(viewer, Some(Party::Member(id)) if st.validators.contains_key(&id));
    if viewer != Some(Party::Key(key)) && !is_validator {
        return json!({ "error": "forbidden: pending queue is visible only to the holder of this key or a validator" });
    }
    // A key the ledger DOES attribute is not addressed here: it has a member
    // id, and serving it by key as well would be a second door onto the same
    // queue with a different gate on it.
    if let Some(id) = st.member_of_key(&key) {
        return json!({ "error": format!("this key is member {id}; read /pending/{id}") });
    }
    pending_for(reads, st, Party::Key(key))
}

fn pending_for(reads: &ReadSide, st: &edet_state::State, party: Party) -> Value {
    edet_view::disclose::pending_for(st, &reads.pending(), party)
}
