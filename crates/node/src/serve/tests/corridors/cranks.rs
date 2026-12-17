//! Tests of the corridor cranks at the ingress: queued once per piece of evidence, refused
//! before the bucket, and each with a bucket of its own.

use ed25519_dalek::SigningKey;
use serde_json::{json, Value};

use edet_kernel::constants::CORRIDOR_WINDOW as W;
use edet_state::apply;
use edet_state::corridor::{mirrors_page_path, sends_page_path};
use edet_state::tx::Tx;
use edet_state::types::{Evidence, Key, Party, SendStatus};

use crate::block::{dev_secret, hex32, pubkey_of, SignedTx};
use crate::serve::core::TX_BUCKET_CAPACITY;
use crate::serve::tests::{next_nonce, solo_cfg};
use crate::serve::{build, submit};

use super::{
    a_send, attested, chain, commit_queued, mirrors_body, open, ours_at, page_of, sent_body, tx_id, OURS, PARTNER,
};

/// **A crank that is stale or cannot verify spends no token.** The bucket a
/// refusal draws on is the corridor's own (kind and partner), and junk is
/// refused at the ingress before it: a wrong number, a forged signature, a
/// key outside the recorded set, and a stale settlement, more than the
/// bucket holds, and then the right one is admitted.
///
/// Mutation that bites: drop the `screen_crank` call before the token in
/// `NodeCore::submit`, or the signature check in `driver::submit`; the
/// junk empties the bucket and the right crank is answered `ET-ING-002`.
#[tokio::test]
async fn a_corridor_crank_that_cannot_apply_is_refused_before_the_bucket() {
    use edet_state::errors::{ET_COR_EVIDENCE, ET_COR_ORDER};
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let stranger = SigningKey::from_bytes(&[0x62; 32]);
    let ledger = ours_at(10, &honest);
    let node = build(solo_cfg(0), ledger).expect("a node");
    node.lock().freeze_limiters();
    let beneficiary = SigningKey::from_bytes(&[0x63; 32]).verifying_key().to_bytes();
    let crank = |n: u64, who: &SigningKey, tweak: &dyn Fn(&mut Evidence)| {
        let path = sends_page_path(OURS, n, 1);
        let mut row = sent_body(&beneficiary, 0);
        row["n"] = json!(n);
        let mut evidence = attested(PARTNER, std::slice::from_ref(who), 12, &path, &page_of(n, vec![row]));
        tweak(&mut evidence);
        SignedTx {
            tx: Tx::CorridorRefuse { partner: PARTNER.into(), evidence },
            nonce: next_nonce(),
            not_after_epoch: 13,
            signers: vec![],
            signatures: vec![],
        }
    };
    let flood = TX_BUCKET_CAPACITY as u64 + 8;
    for i in 0..flood {
        // A number past the window, which the corridor does not wait for.
        let stale = submit(&node, crank(W + 5 + i, &honest, &|_| {})).await;
        assert_eq!(stale, Err(ET_COR_ORDER), "a wrong number is refused as the ledger refuses it");
        // The right number, signed by a key outside the recorded set.
        let outside = submit(&node, crank(0, &stranger, &|_| {})).await;
        assert_eq!(outside, Err(ET_COR_EVIDENCE), "{i}");
        // Inside the set, a forged signature.
        let forged = submit(&node, crank(0, &honest, &|e| e.attestations[0].2 = [7u8; 64])).await;
        assert_eq!(forged, Err(ET_COR_EVIDENCE), "a bad signature is refused off the lock");
        // A different body under the signature.
        let altered = submit(&node, crank(0, &honest, &|e| e.body.push(b' '))).await;
        assert_eq!(altered, Err(ET_COR_EVIDENCE));
    }
    // The queue's own door asks the same screen, before its bucket.
    let direct = node.lock().submit(crank(W + 7, &honest, &|_| {}));
    assert_eq!(direct, Err(ET_COR_ORDER), "the screen is the queue's too, not only the driver's");
    // A settlement of a page naming no send in flight.
    let settle = SignedTx {
        tx: Tx::CorridorSettle {
            partner: PARTNER.into(),
            evidence: attested(
                PARTNER,
                std::slice::from_ref(&honest),
                12,
                &mirrors_page_path(OURS, 3, 1),
                &mirrors_body(3, &[(3, "mirrored")]),
            ),
        },
        nonce: next_nonce(),
        not_after_epoch: 13,
        signers: vec![],
        signatures: vec![],
    };
    assert_eq!(submit(&node, settle).await, Err(ET_COR_ORDER));
    assert_eq!(node.lock().mempool.len(), 0, "none of it was queued");
    // The right one, after all of that, is admitted.
    assert_eq!(submit(&node, crank(0, &honest, &|_| {})).await, Ok(()));
    assert_eq!(node.lock().mempool.len(), 1);
}

/// **A crank is queued once per piece of evidence, however many envelopes
/// carry it.** Nobody signs a crank, so its envelope nonce is free: forty
/// re-nonced copies of one refusal each pass the screen (the number is
/// still unhandled until the first commits), each draws a token and each
/// would take block space for `apply` to refuse all but the first
/// (`ET-COR-003`). The queue holds one entry per (kind, partner, number,
/// path, SHA-256 of the evidence body), answers the others
/// `ET-ING-DUPLICATE` before the bucket and before a signature is checked,
/// and holds nothing back once the entry has left the queue. Another body,
/// another kind and another partner's crank are not the same piece of
/// evidence.
///
/// Mutation that bites: drop the `holds_crank_of` screens in
/// `NodeCore::submit` and `driver::submit`, and the crank key check from
/// `Mempool::admit`; all forty copies are queued.
#[tokio::test]
async fn a_crank_is_queued_once_per_piece_of_evidence() {
    use crate::serve::refusal::ET_ING_DUPLICATE;
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let mut ledger = ours_at(10, &honest);
    a_send(&mut ledger, PARTNER, 0, [9u8; 32], 0, SendStatus::Sent);
    let node = build(solo_cfg(0), ledger).expect("a node");
    node.lock().freeze_limiters();
    let beneficiary = SigningKey::from_bytes(&[0x63; 32]).verifying_key().to_bytes();
    let refusal = |n: u64| {
        let path = sends_page_path(OURS, n, 1);
        let mut row = sent_body(&beneficiary, 0);
        row["n"] = json!(n);
        let evidence = attested(PARTNER, std::slice::from_ref(&honest), 12, &path, &page_of(n, vec![row]));
        SignedTx {
            tx: Tx::CorridorRefuse { partner: PARTNER.into(), evidence },
            nonce: next_nonce(),
            not_after_epoch: 13,
            signers: vec![],
            signatures: vec![],
        }
    };
    let settlement = || SignedTx {
        tx: Tx::CorridorSettle {
            partner: PARTNER.into(),
            evidence: attested(
                PARTNER,
                std::slice::from_ref(&honest),
                12,
                &mirrors_page_path(OURS, 0, 1),
                &mirrors_body(0, &[(0, "mirrored")]),
            ),
        },
        nonce: next_nonce(),
        not_after_epoch: 13,
        signers: vec![],
        signatures: vec![],
    };
    let copies = 40;
    let mut admitted = 0;
    for _ in 0..copies {
        match submit(&node, refusal(0)).await {
            Ok(()) => admitted += 1,
            Err(code) => assert_eq!(code, ET_ING_DUPLICATE, "a copy is named a duplicate"),
        }
    }
    assert_eq!(admitted, 1, "one of {copies} re-nonced copies is admitted");
    assert_eq!(node.lock().mempool.len(), 1, "and one is queued");
    // The queue's own door answers the same, before its bucket: more
    // copies than the bucket holds leave it untouched.
    for _ in 0..TX_BUCKET_CAPACITY as u64 + 8 {
        assert_eq!(node.lock().submit(refusal(0)), Err(ET_ING_DUPLICATE), "the queue's own door too");
    }
    // And before a signature is checked: a copy whose attestation is
    // forged is a duplicate, not a bad signature.
    let mut forged = refusal(0);
    let Tx::CorridorRefuse { evidence, .. } = &mut forged.tx else { unreachable!() };
    evidence.attestations[0].2 = [7u8; 64];
    assert_eq!(submit(&node, forged).await, Err(ET_ING_DUPLICATE));
    // Another number is another piece of evidence, and so is another kind.
    assert_eq!(submit(&node, refusal(1)).await, Ok(()), "another body");
    assert_eq!(submit(&node, settlement()).await, Ok(()), "another kind");
    assert_eq!(submit(&node, settlement()).await, Err(ET_ING_DUPLICATE));
    assert_eq!(node.lock().mempool.len(), 3);
    // Once the entry has left the queue its evidence is free again.
    let gone: Vec<[u8; 32]> = node
        .lock()
        .mempool
        .iter()
        .filter(|(tx, _)| matches!(tx.tx, Tx::CorridorRefuse { .. }))
        .map(|(_, h)| *h)
        .collect();
    node.lock().mempool.evict(&gone);
    assert_eq!(node.lock().mempool.len(), 1);
    assert_eq!(submit(&node, refusal(0)).await, Ok(()), "evidence of an entry that left is free");
}

/// **A refusal or a forward that is not due spends no token, and a crank
/// a block refused is not admitted again at the next** (COR-4). A member
/// paid across holds, in its own pending entry, the page its send is on;
/// posted as a `CorridorRefuse` while the send waits for its signature, or
/// as a `CorridorForward` of a send with no route, it is refused at the
/// ingress as the ledger would refuse it (`ET-COR-006`, `ET-COR-005`),
/// block after block, and the corridor's own due refusal is then admitted:
/// seventy pairs drained nothing. A routed forward the screen cannot fault
/// (no corridor here to its next chain) is refused at commit, and the same
/// body under a fresh nonce is turned away for `REFUSED_CRANK_BLOCKS`
/// blocks, then admitted again.
///
/// Mutations that bite: drop the due test from `screen_crank`'s refusal,
/// or the empty-route test from its forward (the copy is queued, to be
/// refused only at commit and freed there); drop `remember_refused` from
/// `NodeCore::commit_decided` (the routed forward is queued again at once).
#[tokio::test]
async fn a_crank_that_is_not_due_or_was_refused_spends_no_token() {
    use crate::mempool::REFUSED_CRANK_BLOCKS;
    use crate::serve::refusal::ET_ING_DUPLICATE;
    use edet_state::errors::{ET_COR_CLAIM, ET_COR_WAIT};
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let node = build(solo_cfg(0), ours_at(10, &honest)).expect("a node");
    node.lock().freeze_limiters();
    let member1 = pubkey_of(&dev_secret(1));
    let envelope =
        |tx: Tx| SignedTx { tx, nonce: next_nonce(), not_after_epoch: 13, signers: vec![], signatures: vec![] };
    let page = |n: u64, row: Value| {
        let path = sends_page_path(OURS, n, 1);
        attested(PARTNER, std::slice::from_ref(&honest), 12, &path, &page_of(n, vec![row]))
    };
    // Member 1's own send of day 9, waiting for its signature to day 12.
    let mut waiting = sent_body(&member1, 9);
    waiting["n"] = json!(0);
    let refusal = || envelope(Tx::CorridorRefuse { partner: PARTNER.into(), evidence: page(0, waiting.clone()) });
    let forward =
        || envelope(Tx::CorridorForward { partner: PARTNER.into(), n: 0, evidence: page(0, waiting.clone()) });
    let day = edet_kernel::constants::epoch_start(10);
    for i in 0..70u64 {
        assert_eq!(submit(&node, refusal()).await, Err(ET_COR_WAIT), "pair {i}: not due");
        assert_eq!(submit(&node, forward()).await, Err(ET_COR_CLAIM), "pair {i}: a mirror's");
        commit_queued(&node, day + i + 1);
    }
    assert!(node.lock().mempool.is_empty(), "nothing was queued");
    // The corridor's own refusal of a send its partner marked lost.
    let mut lost = sent_body(&member1, 9);
    lost["n"] = json!(1);
    lost["status"] = json!("lost");
    let due = envelope(Tx::CorridorRefuse { partner: PARTNER.into(), evidence: page(1, lost) });
    assert_eq!(submit(&node, due).await, Ok(()), "the corridor's own refusal is admitted");
    commit_queued(&node, day + 100);

    // A forward to a chain this ledger has no corridor to: the screen
    // cannot fault it, the block refuses it (`ET-COR-015`).
    let mut routed = sent_body(&member1, 9);
    routed["n"] = json!(2);
    routed["route"] = json!(["edet-nowhere"]);
    let onward = || envelope(Tx::CorridorForward { partner: PARTNER.into(), n: 2, evidence: page(2, routed.clone()) });
    assert_eq!(submit(&node, onward()).await, Ok(()), "screened in");
    let refused = onward();
    commit_queued(&node, day + 101);
    assert_eq!(node.lock().mempool.refused_len(), 1, "the block refused it");
    assert_eq!(submit(&node, refused.clone()).await, Err(ET_ING_DUPLICATE), "turned away");
    for b in 0..REFUSED_CRANK_BLOCKS - 1 {
        commit_queued(&node, day + 102 + b);
    }
    assert_eq!(submit(&node, onward()).await, Err(ET_ING_DUPLICATE), "for the whole window");
    commit_queued(&node, day + 102 + REFUSED_CRANK_BLOCKS);
    assert_eq!(submit(&node, refused).await, Ok(()), "and admitted again after it");
}

/// **A set update the attesters do not vouch for is refused at the
/// ingress, and the copies that clear it are one entry however its
/// attesters are chosen**: the ledger takes a changed set only when the
/// recorded validators who attested it hold more than a third of the NEW
/// set (`ET-COR-010`), which depends on WHICH of them signed. A copy of the
/// partner's public page attested by validators that do not vouch for the
/// change clears the recorded quorum and `apply` refuses it, so it must not
/// be queued to hold the key against the copy that would apply; and the
/// subsets of one evidence's attesters that do vouch for it must not each
/// take a queue slot. Re-nonced copies of one evidence are one entry too.
///
/// Mutation that bites: drop the vouching clause from
/// `corridor::screen_crank`, and the unvouched copy is queued; put the
/// attesters into `mempool::crank_key`, and the vouched copy by other
/// attesters is a second entry.
#[tokio::test]
async fn a_set_update_is_queued_once_and_only_where_its_attesters_vouch() {
    use crate::serve::refusal::ET_ING_DUPLICATE;
    let signers: Vec<SigningKey> = (0..4u8).map(|i| SigningKey::from_bytes(&[0x71 + i; 32])).collect();
    let newcomer = SigningKey::from_bytes(&[0x79; 32]);
    let key = |s: &SigningKey| s.verifying_key().to_bytes();
    let mut recorded: Vec<(Key, u64)> = signers.iter().map(|s| (key(s), 1)).collect();
    recorded.sort();
    let mut ledger = chain(OURS);
    open(&mut ledger, PARTNER, recorded);
    ledger.epoch = 10;
    // The partner now serves {signers 0, 1, newcomer}.
    let body = json!({
        "chain_id": PARTNER,
        "validators": [
            {"consensus_key": hex32(&key(&signers[0])), "power": 1},
            {"consensus_key": hex32(&key(&signers[1])), "power": 1},
            {"consensus_key": hex32(&key(&newcomer)), "power": 1},
        ],
    });
    let update = |by: &[&SigningKey], height: u64| {
        let by: Vec<SigningKey> = by.iter().map(|s| (*s).clone()).collect();
        SignedTx {
            tx: Tx::CorridorSetUpdate {
                partner: PARTNER.into(),
                evidence: attested(PARTNER, &by, height, "/network/validators", &body),
            },
            nonce: next_nonce(),
            not_after_epoch: 13,
            signers: vec![],
            signatures: vec![],
        }
    };
    // Three of the four recorded sign either way: past two thirds. Only
    // signers 0 and 1 stand in the new set, so a copy needs one of them.
    let unvouched = |h| update(&[&signers[1], &signers[2], &signers[3]], h);
    let vouched = |h| update(&[&signers[0], &signers[1], &signers[2]], h);
    let vouched_by_others = |h| update(&[&signers[0], &signers[1], &signers[3]], h);
    let applies = |tx: SignedTx| {
        let mut copy = ledger.clone();
        apply(&mut copy, tx.tx, tx_id(), tx.not_after_epoch, &[], 0).map(|_| copy)
    };
    assert_eq!(
        applies(unvouched(12)).err().map(|e| e.0),
        Some(edet_state::errors::ET_COR_SET),
        "the ledger refuses this copy"
    );
    assert!(applies(vouched(12)).is_ok(), "and takes the copy whose attesters vouch");
    assert!(applies(vouched_by_others(12)).is_ok(), "and a copy of other attesters who do");

    let node = build(solo_cfg(0), ledger.clone()).expect("a node");
    node.lock().freeze_limiters();
    assert_eq!(
        submit(&node, unvouched(12)).await,
        Err(edet_state::errors::ET_COR_SET),
        "the copy the ledger would refuse is refused at the ingress"
    );
    assert!(node.lock().mempool.is_empty(), "and holds no key");
    assert_eq!(submit(&node, vouched(12)).await, Ok(()));
    // Copies of one evidence under other envelope nonces, and the same
    // body at the same height by other attesters, are one entry.
    for _ in 0..40 {
        assert_eq!(submit(&node, vouched(12)).await, Err(ET_ING_DUPLICATE));
        assert_eq!(submit(&node, vouched_by_others(12)).await, Err(ET_ING_DUPLICATE));
    }
    assert_eq!(node.lock().mempool.len(), 1, "forty copies of each are none queued");
    // A copy at another smallest height is another entry: the record may
    // move past one and not the other.
    assert_eq!(submit(&node, vouched(13)).await, Ok(()));
    assert_eq!(node.lock().mempool.len(), 2);
}

/// **A renewal of the recorded set is admitted at the ingress only when
/// it is due**: the partner's public attestations of the set the record
/// holds, at a height past it, are refused `ET-COR-010` before a token
/// while the record is younger than half its trusting period, though the
/// ledger would take them, so nobody holding the partner's pages posts a
/// free write a partner block; past half the period the same envelope is
/// queued. A unit update naming the recorded unit is refused `ET-COR-013`
/// at the ingress, before its evidence is verified.
///
/// Mutation that bites: drop the `confirm_due` clause from
/// `corridor::screen_crank`; the young renewal is queued.
#[tokio::test]
async fn a_same_set_renewal_is_admitted_at_the_ingress_only_when_due() {
    let signers: Vec<SigningKey> = (0..4u8).map(|i| SigningKey::from_bytes(&[0x71 + i; 32])).collect();
    let key = |s: &SigningKey| s.verifying_key().to_bytes();
    let mut recorded: Vec<(Key, u64)> = signers.iter().map(|s| (key(s), 1)).collect();
    recorded.sort();
    let body = json!({
        "chain_id": PARTNER,
        "validators": recorded.iter().map(|(k, p)| json!({"consensus_key": hex32(k), "power": p})).collect::<Vec<_>>(),
    });
    let mut ledger = chain(OURS);
    open(&mut ledger, PARTNER, recorded);
    assert_eq!(ledger.corridors[PARTNER].recorded_epoch, 0, "the opening dates the record");
    let at = |path: &str, body: &Value, epoch: u64, tx: &dyn Fn(Evidence) -> Tx| SignedTx {
        tx: tx(attested(PARTNER, &signers[..3], 12, path, body)),
        nonce: next_nonce(),
        not_after_epoch: epoch + 3,
        signers: vec![],
        signatures: vec![],
    };
    let renewal = |epoch: u64| {
        at("/network/validators", &body, epoch, &|evidence| Tx::CorridorSetUpdate { partner: PARTNER.into(), evidence })
    };
    let young = edet_kernel::constants::CORRIDOR_TRUST_EPOCHS / 2;
    let day = |epoch: u64| edet_kernel::constants::epoch_start(epoch) + 1;
    ledger.begin_block(day(young));
    assert_eq!(ledger.epoch, young);
    let mut copy = ledger.clone();
    apply(&mut copy, renewal(young).tx, tx_id(), young + 3, &[], 0).expect("the ledger would take it");
    let node = build(solo_cfg(0), ledger.clone()).expect("a node");
    node.lock().freeze_limiters();
    assert_eq!(
        submit(&node, renewal(young)).await,
        Err(edet_state::errors::ET_COR_SET),
        "refused at the ingress while the record is young"
    );
    let unit = at("/corridor/unit", &json!({"chain_id": PARTNER, "v_base_minor": 100_000}), young, &|evidence| {
        Tx::CorridorPartnerUnit { partner: PARTNER.into(), evidence }
    });
    assert_eq!(submit(&node, unit).await, Err(edet_state::errors::ET_COR_UNIT), "the unit recorded");
    assert!(node.lock().mempool.is_empty(), "nothing queued");

    ledger.begin_block(day(young + 1));
    let node = build(solo_cfg(0), ledger).expect("a node");
    node.lock().freeze_limiters();
    assert_eq!(submit(&node, renewal(young + 1)).await, Ok(()), "due, and queued");
}

/// **A mirror's evidence is screened and its signatures verified at the
/// ingress, off the lock, as a crank's are**: a mirror its seller signed
/// over evidence attested by a key outside the recorded set, under a forged
/// signature, or over another body is refused `ET-COR-004`, and one for a
/// number the corridor is past `ET-COR-003`, none of them queued; the queue's
/// own door would have taken the forged one (the bond gate bills the seller,
/// who can pay), so the driver is where junk stops. The honest mirror is
/// admitted.
///
/// Mutation that bites: drop the mirror from `driver::corridor_evidence`;
/// the forged mirror is queued.
#[tokio::test]
async fn a_mirror_whose_evidence_cannot_verify_is_refused_at_the_ingress_off_the_lock() {
    use edet_state::errors::{ET_COR_EVIDENCE, ET_COR_ORDER};
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let stranger = SigningKey::from_bytes(&[0x62; 32]);
    let mut ledger = ours_at(10, &honest);
    ledger
        .corridors
        .get_mut(&PARTNER.to_string())
        .expect("the corridor")
        .next_mirror = 1;
    let node = build(solo_cfg(0), ledger).expect("a node");
    let member0 = pubkey_of(&dev_secret(0));
    let mirror = |n: u64, who: &SigningKey, tweak: &dyn Fn(&mut Evidence)| {
        let path = sends_page_path(OURS, n, 1);
        let mut row = sent_body(&member0, 10);
        row["n"] = json!(n);
        let mut evidence = attested(PARTNER, std::slice::from_ref(who), 12, &path, &page_of(n, vec![row]));
        tweak(&mut evidence);
        let tx = Tx::CorridorMirror {
            partner: PARTNER.into(),
            n,
            evidence,
            seller: Party::Member(0),
            maturity_epochs: 30,
            rate_ppb: edet_state::corridor::RATE_ONE_PPB,
        };
        crate::block::sign_tx(OURS, tx, next_nonce(), 13, &[dev_secret(0)]).expect("signed")
    };
    let forged = || mirror(1, &honest, &|e| e.attestations[0].2 = [7u8; 64]);
    assert_eq!(submit(&node, mirror(1, &stranger, &|_| {})).await, Err(ET_COR_EVIDENCE));
    assert_eq!(submit(&node, forged()).await, Err(ET_COR_EVIDENCE));
    assert_eq!(submit(&node, mirror(1, &honest, &|e| e.body.push(b' '))).await, Err(ET_COR_EVIDENCE));
    assert_eq!(submit(&node, mirror(0, &honest, &|_| {})).await, Err(ET_COR_ORDER));
    assert_eq!(node.lock().mempool.len(), 0, "none of it was queued");
    // The queue's own door verifies a mirror's evidence only in the bond
    // gate, which bills a seller that can pay for a mirror it cannot vet.
    let copy = build(solo_cfg(0), node.lock().replica.state.clone()).expect("a node");
    assert_eq!(copy.lock().submit(forged()), Ok(()), "without the driver");
    // The honest one is admitted.
    assert_eq!(submit(&node, mirror(1, &honest, &|_| {})).await, Ok(()));
    assert_eq!(node.lock().mempool.len(), 1);
}

/// **A corridor's cranks are keyed on their kind and partner**, not on the
/// one bucket every permissionless crank shares: a flood of one corridor's
/// settlements does not empty the bucket another corridor's refusals, or
/// the ledger's own cranks, draw on.
///
/// Mutation that bites: drop the corridor arm of `tx_rate_key`.
#[tokio::test]
async fn the_corridor_cranks_have_buckets_of_their_own() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let mut ledger = ours_at(10, &honest);
    // Sends in flight to settle: more settlements than the bucket holds.
    let flood = TX_BUCKET_CAPACITY as u64 + 4;
    for n in 0..=flood {
        a_send(&mut ledger, PARTNER, n, [9u8; 32], 0, SendStatus::Sent);
    }
    let node = build(solo_cfg(0), ledger).expect("a node");
    node.lock().freeze_limiters();
    let settle = |n: u64| SignedTx {
        tx: Tx::CorridorSettle {
            partner: PARTNER.into(),
            evidence: attested(
                PARTNER,
                std::slice::from_ref(&honest),
                12,
                &mirrors_page_path(OURS, n, 1),
                &mirrors_body(n, &[(n, "mirrored")]),
            ),
        },
        nonce: next_nonce(),
        not_after_epoch: 13,
        signers: vec![],
        signatures: vec![],
    };
    let mut admitted = 0;
    for n in 0..=flood {
        if submit(&node, settle(n)).await.is_ok() {
            admitted += 1;
        }
    }
    assert_eq!(admitted, TX_BUCKET_CAPACITY as u64, "the bucket binds the flood");
    // The service's own refusal, a different kind, is not starved by it.
    let body = page_of(0, vec![sent_body(&[0x63; 32], 0)]);
    let refusal = SignedTx {
        tx: Tx::CorridorRefuse {
            partner: PARTNER.into(),
            evidence: attested(PARTNER, std::slice::from_ref(&honest), 12, &sends_page_path(OURS, 0, 1), &body),
        },
        nonce: next_nonce(),
        not_after_epoch: 13,
        signers: vec![],
        signatures: vec![],
    };
    assert_eq!(submit(&node, refusal).await, Ok(()), "a refusal draws on its own bucket");
}
