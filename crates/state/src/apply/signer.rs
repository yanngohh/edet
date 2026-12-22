//! The deterministic signer rule: which keys a transition needs.

use crate::state::State;
use crate::tx::Tx;
use crate::types::*;

// --------------------------------------------- the deterministic signer rule --

/// **Do these signatures authorise anything at all?** A pure function of
/// committed state, computed without a single flow query, so it is safe to make
/// a BLOCK VALIDITY rule out of.
///
/// An envelope that authorises nothing is refused at dispatch with
/// `ET-MEM-NOT_SIGNER`, and `apply` then REFUNDS its bond and forgets its id —
/// deliberately, because burning the id would let anyone who saw a request in
/// the pending pool strip a signature off it and permanently kill the genuine
/// transaction for free. What that leaves is a transaction that costs its
/// submitter nothing and can be re-applied without limit: measured, 1,000
/// applications of one unauthorised envelope under one id spend zero allowance,
/// encumber zero bonds and record zero ids. And every one of them still costs
/// the node that applies it a `seed_reach` max-flow per signer, because the
/// bond gate runs before dispatch.
///
/// So such an envelope must never reach a block. This is the test, applied in
/// three places for three different reasons:
///
///  - at the ingress (`serve::core::Node::submit`), so it never enters a
///    mempool, which is what keeps an HONEST proposer from building a block
///    every other validator would then have to refuse;
///  - in the pre-vote screen, so a Byzantine proposer's block is voted Invalid
///    rather than committed;
///  - at commit, because a certificate can arrive by sync rather than by vote.
///
/// **It is deliberately conservative.** A `false` here must mean the transition
/// is CERTAIN to fail at dispatch, because refusing a block is severe: anything
/// this cannot decide cheaply and exactly is left to `apply`. So an unknown
/// member or contract asks for nothing (those fail
/// cheaply, and demanding a signature for a row that does not exist would
/// refuse blocks over a typo), and the permissionless cranks require nobody.
///
/// Determinism, which is what makes it usable as a validity rule at all: every
/// voter evaluates it against the same parent state, because the screen already
/// refuses a block whose `app_hash` does not match the state it holds.
pub fn authorises(state: &State, tx: &Tx, signers: &[Key]) -> bool {
    let signed = |id: MemberId| -> bool {
        match state.members.get(&id) {
            // An unknown member asks for nothing: `apply` refuses it with
            // `ET-MEM-001` before it reads anything expensive.
            None => true,
            Some(m) => signers.iter().any(|s| m.has_key(s)),
        }
    };
    let party_signed = |p: &Party| -> bool {
        match p {
            Party::Member(id) => signed(*id),
            Party::Key(k) => match state.member_of_key(k) {
                Some(id) => signed(id),
                // A party named by a key nobody holds is the newcomer whose
                // first trade seats them, and `resolve` already demands that
                // key's own signature.
                None => signers.contains(k),
            },
        }
    };
    // The buyer of a purchase made with no node answering signs with any key
    // its pass named (`signs_as_buyer`).
    let buyer_signed = |p: &Party, offline: Option<OfflineTerms>| -> bool {
        let id = match p {
            Party::Member(id) => *id,
            Party::Key(k) => match state.member_of_key(k) {
                Some(id) => id,
                None => return signers.contains(k),
            },
        };
        state.members.get(&id).is_none_or(|m| signs_as_buyer(m, signers, offline))
    };
    let parties_of = |contract: ContractId| -> Option<(MemberId, MemberId)> {
        state.contracts.get(&contract).map(|c| (c.debtor, c.creditor))
    };
    match tx {
        // The permissionless cranks: nobody is named, and `bond::due` answers
        // `Free` from the schedule before it asks who would pay.
        Tx::MarkExpired { .. } | Tx::ForfeitBonds { .. } | Tx::RotateFinalize { .. } => true,
        // The member's own acts.
        Tx::RegisterGuardians { member, .. }
        | Tx::RotateVeto { member }
        | Tx::SetConsensusKey { member, .. }
        | Tx::Exit { member }
        | Tx::DeclareSeed { member, .. }
        | Tx::Assent { member, .. }
        | Tx::Stay { member } => signed(*member),
        Tx::Withdraw { author, .. } => signed(*author),
        Tx::ListBeneficiaries { supporter, .. } => signed(*supporter),
        Tx::ArbAttest { arbiter, .. } => signed(*arbiter),
        Tx::Propose { author, .. } => signed(*author),
        // Key recovery: a THRESHOLD of the member's own guardians, which is
        // countable here exactly as `rotate_request` counts it. A member with
        // no guardian config asks for nothing — that call fails cheaply on the
        // missing config.
        // **And every key it parks has signed**, the new device's own
        // signature (`rotate_request`): a request whose new key has not yet
        // co-signed waits in the pending pool and is not a transaction.
        Tx::RotateRequest { member, new_keys } => match state.members.get(member).and_then(|m| m.guardian.as_ref()) {
            None => true,
            Some(cfg) => {
                cfg.guardians.iter().filter(|&&g| signed(g)).count() as u32 >= cfg.threshold
                    && new_keys.iter().all(|nk| signers.contains(nk))
            }
        },
        // Both sides of a trade, either of which may be named by key. A
        // repayment in kind is no exception: its creditor signs it, and
        // guardians rotate a lost key first (`sale::repay`).
        Tx::Sale { seller, buyer, offline, .. } => party_signed(seller) && buyer_signed(buyer, *offline),
        // Both parties to an existing IOU.
        Tx::Extend { contract, .. } => match parties_of(*contract) {
            None => true,
            Some((debtor, creditor)) => signed(debtor) && signed(creditor),
        },
        // A corridor send is its sender's; a mirror is its beneficiary's, who
        // consents to what the rule leaves it. The corridor row signs nothing
        // on either side, and the other five are cranks: the evidence is the
        // authority, and `apply` verifies it.
        Tx::CorridorSend { sender, .. } => signed(*sender),
        Tx::CorridorMirror { seller, .. } => party_signed(seller),
        Tx::CorridorRefuse { .. }
        | Tx::CorridorSettle { .. }
        | Tx::CorridorSetUpdate { .. }
        | Tx::CorridorPartnerUnit { .. }
        | Tx::CorridorForward { .. } => true,
    }
}

/// **Whether `signers` sign for `m` as the buyer of a purchase**: one of its
/// keys, or, for a purchase made with no node answering, one the pass it was
/// made under named, which a rotation asked for no earlier than the pass was
/// read may have retired since (`Member::signs_under_pass`). The seller's
/// side and every other act read the live keys alone.
pub(crate) fn signs_as_buyer(m: &Member, signers: &[Key], offline: Option<OfflineTerms>) -> bool {
    match offline {
        Some(o) => signers.iter().any(|s| m.signs_under_pass(s, o.pass_epoch)),
        None => signers.iter().any(|s| m.has_key(s)),
    }
}

/// **Whether `key`, retired, signs `tx` as the buyer of a purchase made with
/// no node answering under a pass that named it** (`signs_as_buyer`): the one
/// signature of a retired key a node takes at its ingress
/// (`serve::core::NodeCore::submit`).
pub fn retired_key_signs_as_buyer(state: &State, tx: &Tx, key: &Key) -> bool {
    let Tx::Sale { buyer, offline: Some(o), .. } = tx else { return false };
    let id = match buyer {
        Party::Member(id) => Some(*id),
        Party::Key(k) => state.member_of_key(k),
    };
    id.and_then(|id| state.members.get(&id))
        .is_some_and(|m| !m.has_key(key) && m.signs_under_pass(key, o.pass_epoch))
}
