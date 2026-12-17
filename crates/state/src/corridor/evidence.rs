//! The evidence a partner chain gives for what it records, and the screens
//! that decide whether it is taken.

use std::collections::BTreeMap;

use ed25519_dalek::{Signature, VerifyingKey};

use crate::attest::{attest_digest_of, body_hash};
use crate::errors::*;
use crate::state::State;
use crate::tx::Tx;
use crate::types::*;

use super::transitions::{due_on_page, normalised};
use super::window::{is_past, unhandled};
use super::wire::{
    covering_page_path, mirrors_page_path_of, page_of_body, page_path_of, row_of, NetworkBody, UnitBody, UNIT_PATH,
    VALIDATORS_PATH,
};
use super::{confirm_due, in_trust, open_corridor, trusted_corridor, OnPartner, Quorum};

/// Verify `evidence` against the partner's recorded set at more than a third
/// of its power: the body it carries and `height_min`, or `ET-COR-004`.
///
/// `partner_chain_id` is the chain the answer was served BY (the signed
/// message names it), `expected_path` the path the transition asks for, and
/// the path in the evidence must equal it exactly. Every attesting key is in
/// `partner_set` and named once, and each signature verifies over the
/// attestation message (`attest::attest_digest`) for `(partner chain id, the
/// height IT names, "GET", path, body, nonce)`.
///
/// **Attestations at different partner heights pool**: each says that a state
/// no older than its height served exactly these bytes, so the state at the
/// SMALLEST of them already held the body. That height is the one every rule
/// compares (`height_min`): every attestation in the evidence counts toward
/// the quorum, so it is the smallest over all of them.
pub fn verify_evidence<'a>(
    partner_chain_id: &str,
    partner_set: &[(Key, u64)],
    expected_path: &str,
    evidence: &'a Evidence,
) -> Res<(&'a [u8], u64)> {
    verify_evidence_at(partner_chain_id, partner_set, expected_path, evidence, Quorum::Third)
}

/// `verify_evidence` at the quorum a transition names: the body and
/// `height_min`.
pub fn verify_evidence_at<'a>(
    partner_chain_id: &str,
    partner_set: &[(Key, u64)],
    expected_path: &str,
    evidence: &'a Evidence,
    quorum: Quorum,
) -> Res<(&'a [u8], u64)> {
    screen_evidence(partner_set, expected_path, evidence, quorum)?;
    if !signatures_hold(partner_chain_id, evidence) {
        return Err(Error(ET_COR_EVIDENCE));
    }
    let height = height_min(evidence).ok_or(Error(ET_COR_EVIDENCE))?;
    Ok((&evidence.body, height))
}

/// **The smallest partner height the evidence's attestations name**: the
/// height a state held the body at, read without a curve operation. `None`
/// for evidence that carries no attestation, which no quorum admits.
pub fn height_min(evidence: &Evidence) -> Option<u64> {
    evidence.attestations.iter().map(|&(_, height, _)| height).min()
}

/// **Everything about evidence that costs no curve operation**: the path is
/// the one asked for, every attesting key is in the recorded set and named
/// once, and their power is above the quorum's share of the set's. The first
/// half of `verify_evidence_at`, and what a node's ingress asks of a crank
/// before it spends anything on it: the number of signatures a transaction can
/// then force anyone to check is at most the set's.
pub fn screen_evidence(
    partner_set: &[(Key, u64)],
    expected_path: &str,
    evidence: &Evidence,
    quorum: Quorum,
) -> Res<()> {
    let refused = Error(ET_COR_EVIDENCE);
    if evidence.path != expected_path {
        return Err(refused);
    }
    // Who attests, before any signature is checked: a key outside the set or
    // named twice costs nothing to refuse, and the number of signatures
    // checked is then at most the set's.
    let mut seen: std::collections::BTreeSet<&Key> = Default::default();
    let mut power: u128 = 0;
    for (key, _, _) in &evidence.attestations {
        let Some(&(_, p)) = partner_set.iter().find(|(set_key, _)| set_key == key) else {
            return Err(refused);
        };
        if !seen.insert(key) {
            return Err(refused);
        }
        power += p as u128;
    }
    let total: u128 = partner_set.iter().map(|&(_, p)| p as u128).sum();
    if total == 0 || !quorum.clears(power, total) {
        return Err(refused);
    }
    Ok(())
}

/// **Whether every attestation is a signature of its key over the attestation
/// message** for `(partner chain id, its own height, "GET", path, body,
/// nonce)`: the curve half of `verify_evidence_at`, run by a node off its
/// lock. The body is hashed once and the message formed once a height.
pub fn signatures_hold(partner_chain_id: &str, evidence: &Evidence) -> bool {
    let hash = body_hash(&evidence.body);
    let mut digests: BTreeMap<u64, [u8; 32]> = BTreeMap::new();
    evidence.attestations.iter().all(|(key, height, signature)| {
        let digest = *digests.entry(*height).or_insert_with(|| {
            attest_digest_of(partner_chain_id, *height, "GET", &evidence.path, &evidence.nonce, &hash)
        });
        VerifyingKey::from_bytes(key)
            .and_then(|verifying| verifying.verify_strict(&digest, &Signature::from_bytes(signature)))
            .is_ok()
    })
}

/// **A corridor crank, screened without a signature checked**: the five
/// transitions nobody signs (`CorridorRefuse`, `CorridorSettle`,
/// `CorridorSetUpdate`, `CorridorPartnerUnit`, `CorridorForward`) against the
/// ledger as it stands, by what is cheap to know and cannot be mended by
/// waiting: the corridor is there and open (a settlement needs it there), the
/// page covers a number of the window not yet handled (a refusal, which asks
/// a page of this chain's line) or a send in flight (a settlement, a page of
/// the partner's record), the number is one of the window not yet handled (a
/// forward), the smallest attested height is past the recorded one (a set
/// update, a unit update), the path is the one asked for, the attesting
/// keys are in the recorded set with the quorum's power, and a set update that
/// changes the set is vouched for by its attesters (`vouched_by_attesters`).
/// `Ok(false)` for a transaction that is no such crank.
///
/// A refusal page is read too, and refused where it names no number whose
/// refusal is due (`due_on_page`, as `refuse` refuses it), and a forward of a
/// number the page shows with no route (a mirror's). What `apply` refuses on
/// these grounds it refuses with these codes; a node's ingress asks it before
/// it spends a token or checks a signature on an envelope that carries none to
/// pay for it (the due test reads each row's beneficiary key as a point, and
/// whether it is spoken for, a lookup since `State::key_claimed`). **And one
/// thing `apply` takes**: a set update naming the recorded set before the record is due to
/// be read again (`confirm_due`). Any holder of the partner's public
/// attestations could post one at every partner height, a free, anonymous and
/// durable write a block, the partner's clock renewing the precondition each
/// time; a node's own service submits one only when it is due. What a
/// proposer includes anyway applies as before: the screen is the ingress's,
/// not the ledger's. A unit update naming the recorded unit is refused here as
/// `apply` refuses it, before the evidence is verified.
pub fn screen_crank(state: &State, tx: &Tx) -> Res<bool> {
    match tx {
        Tx::CorridorRefuse { partner, evidence } => {
            let corridor = trusted_corridor(state, partner)?;
            let (from, limit) = page_path_of(&state.chain_id, evidence)?;
            if !(from..from.saturating_add(limit)).any(|n| unhandled(corridor, n)) {
                return Err(Error(ET_COR_ORDER));
            }
            screen_evidence(&corridor.partner_set, &evidence.path, evidence, Quorum::Third)?;
            // **Some number on the page is due** (`due_on_page`), read off the
            // page in hand: a beneficiary's own entry carries a page of the
            // line, and posted as a refusal inside its wait it is refused here
            // as `refuse` refuses it, before a token, and holds no queue slot.
            let page = page_of_body(state, partner, evidence)?;
            due_on_page(state, partner, corridor, &page, from, limit, state.calendar_epoch(state.epoch))?;
        }
        Tx::CorridorSettle { partner, evidence } => {
            let corridor = state.corridors.get(partner).ok_or(Error(ET_COR_NOT_OPEN))?;
            in_trust(state, corridor)?;
            let (from, limit) = mirrors_page_path_of(&state.chain_id, evidence)?;
            if corridor.in_flight.range(from..from.saturating_add(limit)).next().is_none() {
                return Err(Error(ET_COR_ORDER));
            }
            screen_evidence(&corridor.partner_set, &evidence.path, evidence, Quorum::Third)?;
        }
        Tx::CorridorSetUpdate { partner, evidence } => {
            let corridor = open_corridor(state, partner)?;
            if height_min(evidence).is_some_and(|h| h <= corridor.partner_height) {
                return Err(Error(ET_COR_SET));
            }
            screen_evidence(&corridor.partner_set, VALIDATORS_PATH, evidence, Quorum::TwoThirds)?;
            // A changed set is followed only where the attesters vouch for it
            // (`set_update`), which is a property of who signed and of the
            // body, both in hand: a copy the ledger would refuse on that is
            // refused here, so every copy that clears the ingress applies the
            // same.
            let set = set_of_body(partner, &evidence.body)?;
            if set != corridor.partner_set && !vouched_by_attesters(&set, evidence) {
                return Err(Error(ET_COR_SET));
            }
            if set == corridor.partner_set && !confirm_due(state.epoch, corridor.recorded_epoch) {
                return Err(Error(ET_COR_SET));
            }
        }
        Tx::CorridorPartnerUnit { partner, evidence } => {
            let corridor = trusted_corridor(state, partner)?;
            if height_min(evidence).is_some_and(|h| h <= corridor.unit_height) {
                return Err(Error(ET_COR_UNIT));
            }
            screen_evidence(&corridor.partner_set, UNIT_PATH, evidence, Quorum::TwoThirds)?;
            let body: UnitBody = serde_json::from_slice(&evidence.body).map_err(|_| Error(ET_COR_CLAIM))?;
            if body.v_base_minor == corridor.partner_unit {
                return Err(Error(ET_COR_UNIT));
            }
        }
        Tx::CorridorForward { partner, n, evidence } => {
            let corridor = trusted_corridor(state, partner)?;
            if !unhandled(corridor, *n) {
                return Err(Error(ET_COR_ORDER));
            }
            let path = covering_page_path(&state.chain_id, evidence, *n)?;
            screen_evidence(&corridor.partner_set, path, evidence, Quorum::Third)?;
            // **A send the page shows with no route is a mirror's**, and
            // `forward` refuses it (`ET-COR-005`): refused here before a token.
            if let Ok(OnPartner::Sent(sent)) = row_of(&page_of_body(state, partner, evidence)?, *n) {
                if sent.route.is_empty() {
                    return Err(Error(ET_COR_CLAIM));
                }
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// **A mirror, screened without a signature checked**: the corridor open, the
/// number not one the corridor is past (`is_past`, `ET-COR-003`), the path a
/// page of this chain's line that covers the number (`covering_page_path`)
/// and the attesting keys in the recorded set with more than a third of its
/// power (`screen_evidence`). `Ok(false)` for a transaction that is no
/// mirror.
///
/// What a node's ingress asks of a mirror before it verifies the evidence's
/// signatures OFF its lock (`signatures_hold`, in `driver::submit`), as it
/// does for a crank, so a mirror carrying junk evidence never reaches the
/// bond gate, which verifies them under the lock (`bond::mirror_row`). Only
/// what no later block can mend: a number past the window's far edge, or a
/// rate other than the one in force, may be what a node a block behind has
/// not seen yet, and is left to the gate and to `apply`.
pub fn screen_mirror(state: &State, tx: &Tx) -> Res<bool> {
    let Tx::CorridorMirror { partner, n, evidence, .. } = tx else { return Ok(false) };
    let corridor = trusted_corridor(state, partner)?;
    if is_past(corridor, *n) {
        return Err(Error(ET_COR_ORDER));
    }
    let path = covering_page_path(&state.chain_id, evidence, *n)?;
    screen_evidence(&corridor.partner_set, path, evidence, Quorum::Third)?;
    Ok(true)
}

// ------------------------------------------------------------ the bodies --

/// A key as the served views write it: 64 hex characters.
pub(super) fn key_from_hex(s: &str) -> Option<Key> {
    if s.len() != 64 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, chunk) in s.as_bytes().chunks(2).enumerate() {
        out[i] = u8::from_str_radix(std::str::from_utf8(chunk).ok()?, 16).ok()?;
    }
    Some(out)
}

/// **The validator set a `/network/validators` body names**, in the order the
/// ledger records one: the chain id is the partner's, every key a 64-digit
/// hex string, and the set is non-empty with no key twice (`normalised`).
pub(super) fn set_of_body(partner: &str, body: &[u8]) -> Res<Vec<(Key, u64)>> {
    let claim = Error(ET_COR_CLAIM);
    let body: NetworkBody = serde_json::from_slice(body).map_err(|_| claim)?;
    if body.chain_id != partner {
        return Err(claim);
    }
    let mut set = Vec::with_capacity(body.validators.len());
    for v in &body.validators {
        set.push((key_from_hex(&v.consensus_key).ok_or(claim)?, v.power));
    }
    normalised(set).ok_or(Error(ET_COR_SET))
}

/// **Whether the keys that attested a changed set hold more than a third of
/// the NEW set's power**: each attester counted at the power `set` gives its
/// key, none where it is not in it. The evidence has been screened (every
/// attester is in the recorded set and named once). The recorded set's quorum
/// says its own validators speak; this says enough of them stand in the set
/// they speak of, so a set that keeps almost nothing of the record is
/// followed by the repointing and by nothing a handful of old keys can sign.
pub fn vouched_by_attesters(set: &[(Key, u64)], evidence: &Evidence) -> bool {
    let total: u128 = set.iter().map(|&(_, p)| p as u128).sum();
    let power: u128 = evidence
        .attestations
        .iter()
        .filter_map(|(key, _, _)| set.binary_search_by_key(key, |&(k, _)| k).ok().map(|i| set[i].1 as u128))
        .sum();
    Quorum::Third.clears(power, total)
}
