//! The inclusion proofs of the ledger's root, as JSON.

use serde_json::{json, Value};

use edet_view::disclose::viewer_is_validator;

use crate::serve::core::NodeCore;

use super::hex_bytes;

/// A record's inclusion proof against this node's current state root.
///
/// P-4: without this a member holds nothing but the node's unsigned word.
/// `/head` publishes the `app_hash` a proof verifies against, so two nodes can
/// be compared; this is the other half — the evidence a member can KEEP, hand
/// to an arbitrator who has never run edet, and check again later against a
/// published root. The design names member-held commitments as the mitigation
/// for a `>2/3` federation rewriting history, and until a member can obtain
/// one that mitigation is a claim rather than a mechanism.
///
/// **Gated exactly as tightly as reading the record it proves.** A proof
/// discloses its leaf VERBATIM — the whole codec-encoded record, amounts
/// unbucketed and counterparties named — so an ungated proof endpoint would
/// hand back through a side door precisely what `/member/:id` and
/// `contract_view` withhold. The rule is therefore the same `full_access` the
/// read uses, not a weaker one: the member themself, a party to the contract,
/// or a validator. That is also enough for the purpose, which is proving
/// things about your OWN position.
///
/// The root and height travel WITH the proof, resolved under the same lock, so
/// a client is never left pairing a proof with a root it raced against.
fn proof_reply(core: &NodeCore, proof: Option<edet_state::root::InclusionProof>) -> Value {
    match proof {
        Some(p) => json!({
            "height": core.head(),
            "app_hash": crate::block::hex32(&core.replica.app_hash()),
            "proof": proof_json(&p),
        }),
        // Distinct from a refusal: the record genuinely is not in this
        // section. Presence is all this format proves — absence is provable
        // against the same leaves (they are key-ordered, each commits its
        // index, and each section commits its leaf count) but is not
        // implemented.
        None => json!({ "proof": Value::Null }),
    }
}

/// The wire shape: hashes and byte strings as hex, section as a lowercase
/// name. Hand-built rather than serde-derived so the client's verifier reads
/// one documented encoding instead of whatever `Vec<u8>` happens to serialise
/// as — the two implementations are byte-for-byte cross-pinned, so the wire
/// format is part of the security argument, not a detail.
fn proof_json(p: &edet_state::root::InclusionProof) -> Value {
    let hexes = |hs: &[[u8; 32]]| hs.iter().map(crate::block::hex32).collect::<Vec<_>>();
    json!({
        "section": section_name(p.section),
        "index": p.index,
        "leaf_count": p.leaf_count,
        "key": hex_bytes(&p.key),
        "value": hex_bytes(&p.value),
        "leaf_salt": crate::block::hex32(&p.leaf_salt),
        "path": hexes(&p.path),
        "section_path": hexes(&p.section_path),
    })
}

fn section_name(s: edet_state::root::Section) -> &'static str {
    use edet_state::root::Section;
    match s {
        Section::Members => "members",
        Section::Contracts => "contracts",
        Section::Proposals => "proposals",
        Section::Validators => "validators",
        Section::Stakes => "stakes",
        Section::Replay => "replay",
        Section::Ledger => "ledger",
        Section::Corridors => "corridors",
    }
}

/// Prove member `id`'s record. `full_access` — the member themself or a
/// validator — mirroring `member`'s own rule for the unbucketed figures this
/// leaf contains.
pub fn proof_member(core: &NodeCore, id: u64, viewer: Option<u64>) -> Value {
    let st = &core.replica.state;
    if !(viewer == Some(id) || viewer_is_validator(st, viewer)) {
        return json!({ "error": "forbidden: a proof discloses the whole record, so it needs the same access the record does" });
    }
    match core.replica.prove_member(id) {
        Ok(p) => proof_reply(core, p),
        Err(e) => json!({ "error": format!("proof unavailable: {e}") }),
    }
}

/// Prove contract `id`'s record. A party or a validator — the same rule
/// `contract_view` applies to the counterparty identities this leaf names.
/// A named arbiter is deliberately NOT enough: `contract_view` grants them the
/// tribunal fields, not the parties' figures, and a proof cannot disclose less
/// than its leaf.
pub fn proof_contract(core: &NodeCore, id: u64, viewer: Option<u64>) -> Value {
    let st = &core.replica.state;
    let party = st
        .contracts
        .get(&id)
        .map(|c| viewer.is_some_and(|v| v == c.debtor || v == c.creditor))
        .unwrap_or(false);
    if !(party || viewer_is_validator(st, viewer)) {
        return json!({ "error": "forbidden: a proof discloses the whole record, so it needs the same access the record does" });
    }
    match core.replica.prove_contract(id) {
        Ok(p) => proof_reply(core, p),
        Err(e) => json!({ "error": format!("proof unavailable: {e}") }),
    }
}
