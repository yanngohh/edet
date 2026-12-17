//! Tests of the corridor service following a partner: its validator set, its unit and its
//! rate, and the strong and stale validators that vouch for them.

use std::sync::{Arc, Mutex};

use ed25519_dalek::{Signer, SigningKey};
use serde_json::Value;

use edet_state::apply;
use edet_state::tx::Tx;
use edet_state::types::{Key, Party, SendStatus};

use crate::block::{hex32, SignedTx};
use crate::corridor::{CorridorsConfig, Service};
use crate::serve::tests::{get_json, solo_cfg, start_solo};
use crate::serve::{build, Node};

use super::{
    a_send, chain, hex, open, ours_at, partner_node, partner_nodes, queued, reads_as_a_validator, service,
    service_over, set_of, tx_id, validator_signers, OURS, PARTNER,
};

fn service_of(node: &Arc<Node>, url: &str, lines: &Arc<Mutex<Vec<String>>>) -> Arc<Service> {
    let sink = lines.clone();
    Arc::new(Service::new(
        node.clone(),
        CorridorsConfig { poll_secs: 1, partners: [(PARTNER.to_string(), vec![url.to_string()])].into() },
        Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_string())),
    ))
}

/// **The service reads a partner's send as a validator of the set the
/// partner records for this chain**, against a real partner node that
/// seals its corridor views. A node that signs nothing is answered 404,
/// opens nothing and says why; signed with a consensus key the partner
/// records, the same read is answered and the beneficiary is asked to sign.
///
/// Mutation that bites: send the service's reads without the credential;
/// the partner answers 404 and nothing is opened.
#[tokio::test]
async fn corridor_service_reads_a_partners_sealed_send_as_a_validator_it_records() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let k_key = SigningKey::from_bytes(&[0x63; 32]).verifying_key().to_bytes();
    let mut partner = chain(PARTNER);
    open(&mut partner, OURS, set_of(&chain(OURS)));
    a_send(&mut partner, OURS, 0, k_key, 10, SendStatus::Sent);
    let (_partner, url) = partner_node(partner, 12, &honest).await;
    let node = build(solo_cfg(0), ours_at(10, &honest)).expect("a node");
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service_of(&node, &url, &lines);

    service.poll().await;
    assert!(node.lock().pending.corridor_entries(PARTNER).is_empty(), "an unsigned read is answered nothing");
    let said = lines.lock().unwrap().join("\n");
    assert!(said.contains("holds no consensus key the ledger names"), "and the node says why: {said}");

    reads_as_a_validator(&node);
    service.poll().await;
    let core = node.lock();
    let (_, entry) = core
        .pending
        .corridor_entry(PARTNER, 0)
        .expect("the signed read opens the entry");
    assert_eq!(entry.required, vec![Party::Key(k_key)]);
}

/// **A validator that rotated its consensus key is still counted under the
/// key it rotated from**, while its ring holds it: the partner node serves
/// a corridor read attested under the key the ledger names now and, in
/// `x-edet-attest-prior`, under the old one; a ledger whose record names
/// the old key builds the set update from it and applies it, the two
/// validators that kept their keys standing behind the new set. The prior
/// header is on the views a partner reads and on no other.
///
/// Mutation that bites: drop the prior header from `attest_answer`, or its
/// parsing from the service's read; the record names no key that attested
/// and the set is not followed.
#[tokio::test]
async fn a_rotated_validator_is_counted_under_the_key_it_rotated_from() {
    let old = SigningKey::from_bytes(&[0x61; 32]);
    let new = SigningKey::from_bytes(&[0x64; 32]);
    // The partner's first validator rotated from `old` to `new`; the other
    // two kept the keys they had.
    let steady = validator_signers(3);
    let mut partner = chain(PARTNER);
    partner.members.get_mut(&0).expect("a founder").consensus_key = Some(new.verifying_key().to_bytes());
    let (partner_node, url) = partner_node(partner.clone(), 12, &new).await;
    let (_a, url_a) = self::partner_node(partner.clone(), 12, &steady[1]).await;
    let (_b, url_b) = self::partner_node(partner.clone(), 12, &steady[2]).await;
    let prior = old.clone();
    let _ = partner_node
        .prior_attestor
        .set(Box::new(move |_height, digest| vec![(prior.verifying_key().to_bytes(), prior.sign(digest).to_bytes())]));
    let client = reqwest::Client::new();
    let asked = |path: &'static str| {
        let (client, url) = (client.clone(), url.clone());
        async move {
            let res = client
                .get(format!("{url}{path}"))
                .header(crate::attest::NONCE_HEADER, hex(&[1u8; 16]))
                .send()
                .await
                .expect("get");
            res.headers().get(crate::attest::PRIOR_HEADER).is_some()
        }
    };
    assert!(asked("/network/validators").await, "a partner's read carries the prior key's attestation");
    assert!(asked("/corridor/unit").await);
    assert!(!asked("/params").await, "a wallet's read does not");

    // Our ledger records the set as it stood: the old key and the two
    // that stayed.
    let mut ledger = chain(OURS);
    let recorded: Vec<(Key, u64)> = [&old, &steady[1], &steady[2]]
        .iter()
        .map(|k| (k.verifying_key().to_bytes(), 1))
        .collect();
    open(&mut ledger, PARTNER, recorded);
    ledger.epoch = 10;
    let node = build(solo_cfg(0), ledger.clone()).expect("a node");
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service_over(&node, vec![url, url_a, url_b], &lines);
    service.poll().await;
    let update = {
        let core = node.lock();
        let found = core
            .mempool
            .iter()
            .map(|(tx, _)| tx.clone())
            .find(|tx| matches!(tx.tx, Tx::CorridorSetUpdate { .. }));
        found.unwrap_or_else(|| panic!("the set update is queued: {:?}", lines.lock().unwrap()))
    };
    let mut applied = ledger;
    apply(&mut applied, update.tx, tx_id(), update.not_after_epoch, &[], 0).expect("the ledger applies it");
    assert_eq!(applied.corridors[PARTNER].partner_set, set_of(&partner));
    assert_eq!(applied.corridors[PARTNER].partner_height, 12);
}

/// **The service reads an unchanged set again once the record is older
/// than half its trusting period**, and not before: the partner serves the
/// set the ledger records, at a height past the recorded one, and the
/// duty submits the update (`Duty::Confirm`) that renews the record; the
/// ledger applies it, moving the height and the epoch the set was recorded
/// and not the set.
///
/// Mutation that bites: drop the `confirm_due` clause from `Service::set`
/// (it submits at once, and at epoch 45 queues one), or make an unchanged
/// set return before it (it queues none at 46).
#[tokio::test]
async fn the_service_reads_an_unchanged_set_again_at_half_the_trusting_period() {
    let half = edet_kernel::constants::CORRIDOR_TRUST_EPOCHS / 2;
    let steady = validator_signers(3);
    let partner = chain(PARTNER);
    let (_nodes, urls) = partner_nodes(&partner, &steady, usize::MAX).await;
    let mut ledger = chain(OURS);
    open(&mut ledger, PARTNER, set_of(&partner));
    ledger.epoch = half;
    ledger.applied_by_expiry = Default::default();
    let node = build(solo_cfg(0), ledger.clone()).expect("a node");
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service_over(&node, urls, &lines);
    let updates = || queued(&node, |tx| matches!(tx, Tx::CorridorSetUpdate { .. }));
    service.poll().await;
    assert!(updates().is_empty(), "the record is half its period old, not older: {:?}", lines.lock().unwrap());

    {
        let mut core = node.lock();
        core.replica.state.epoch = half + 1;
        core.moved();
    }
    service.poll().await;
    service.poll().await;
    assert_eq!(updates().len(), 1, "once, and not twice: {:?}", lines.lock().unwrap());
    let mut applied = ledger;
    applied.epoch = half + 1;
    let update = updates().remove(0);
    apply(&mut applied, update.tx, tx_id(), update.not_after_epoch, &[], 0).expect("the ledger applies it");
    let c = &applied.corridors[PARTNER];
    assert_eq!((c.partner_set.clone(), c.partner_height, c.recorded_epoch), (set_of(&partner), 12, half + 1));
}

/// **A changed set the recorded validators do not stand behind is said and
/// not submitted**: the partner's validators all hold new keys, so the
/// keys the record names who attest it are in none of the new set, and the
/// ledger would refuse the update (`ET-COR-010`); the service names why and
/// that a repointing follows it, and queues nothing.
///
/// Mutation that bites: drop the `vouched_by_attesters` clause from
/// `Service::set`; the update is queued and refused at commit.
#[tokio::test]
async fn a_changed_set_nobody_recorded_stands_behind_is_said_and_not_submitted() {
    let steady = validator_signers(3);
    let mut partner = chain(PARTNER);
    for id in 0..3u8 {
        let key = SigningKey::from_bytes(&[0x90 + id; 32]).verifying_key().to_bytes();
        partner.members.get_mut(&id.into()).expect("a founder").consensus_key = Some(key);
    }
    let (_nodes, urls) = partner_nodes(&partner, &steady, usize::MAX).await;
    let mut ledger = chain(OURS);
    open(&mut ledger, PARTNER, set_of(&chain(PARTNER)));
    ledger.epoch = 10;
    let node = build(solo_cfg(0), ledger).expect("a node");
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service_over(&node, urls, &lines);
    service.poll().await;
    let said = lines.lock().unwrap().join("\n");
    assert!(said.contains("no update can follow it") && said.contains("repointing"), "{said}");
    assert!(queued(&node, |tx| matches!(tx, Tx::CorridorSetUpdate { .. })).is_empty(), "{said}");
}

/// **A record past its trusting period is read again and nothing else is
/// done on it**: the partner re-denominated, but the service builds no
/// unit update from a set the ledger would refuse it on, says once that
/// the record lapsed and how it is renewed, and submits the update that
/// reads the set again; the same service on the renewed record builds the
/// unit update.
///
/// Mutation that bites: drop the `lapsed` clause from `poll_one`; the
/// service builds the unit update and the ingress refuses it `ET-COR-017`.
#[tokio::test]
async fn a_lapsed_record_is_read_again_and_nothing_else_is_done_on_it() {
    let steady = validator_signers(3);
    let mut partner = chain(PARTNER);
    partner.params.v_base = 800.0;
    let (_nodes, urls) = partner_nodes(&partner, &steady, usize::MAX).await;
    let mut ledger = chain(OURS);
    open(&mut ledger, PARTNER, set_of(&partner));
    ledger.epoch = edet_kernel::constants::CORRIDOR_TRUST_EPOCHS + 1;
    ledger.applied_by_expiry = Default::default();
    let node = build(solo_cfg(0), ledger.clone()).expect("a node");
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service_over(&node, urls.clone(), &lines);
    service.poll().await;
    service.poll().await;
    let said = lines.lock().unwrap().join("\n");
    assert_eq!(said.matches("nothing it attests counts").count(), 1, "said once: {said}");
    assert!(said.contains("ET-COR-017"), "{said}");
    assert!(!said.contains("refused at the ingress"), "nothing was built on the record: {said}");
    assert!(queued(&node, |tx| matches!(tx, Tx::CorridorPartnerUnit { .. })).is_empty());
    let updates = queued(&node, |tx| matches!(tx, Tx::CorridorSetUpdate { .. }));
    assert_eq!(updates.len(), 1, "the one duty that mends it: {said}");

    // The record read again, the same service follows the unit.
    let mut renewed = ledger;
    apply(&mut renewed, updates[0].tx.clone(), tx_id(), updates[0].not_after_epoch, &[], 0)
        .expect("the ledger applies it");
    let node = build(solo_cfg(0), renewed).expect("a node");
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service_over(&node, urls, &lines);
    service.poll().await;
    assert_eq!(
        queued(&node, |tx| matches!(tx, Tx::CorridorPartnerUnit { .. })).len(),
        1,
        "{:?}",
        lines.lock().unwrap()
    );
}

/// **`/corridors` serves the rate the partner pays and its forwarding dial
/// as this node last saw them, and nothing until it has.** The partner's
/// ledger pays 0.98 of its units for one of ours on its corridor to us,
/// with its dial on; before the service has read its row the listing says
/// `partner_rate_ppb: null` and `partner_forwarding: null`, after one poll
/// it says the partner's figure and dial, attested by the one validator
/// this ledger records for it; a partner that then closed its side is
/// forgotten, and the figures stay off a corridor that is not open here.
/// The ledger's own fields do not move with them.
///
/// Mutation that bites: drop the rate duty from `poll_one`, or serve
/// `disclose::corridors` again from the handler; the row stays `null`.
#[tokio::test]
async fn corridors_serve_the_partners_rate_as_this_node_last_saw_it() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let mut partner = chain(PARTNER);
    open(&mut partner, OURS, set_of(&chain(OURS)));
    let theirs = partner
        .corridors
        .get_mut(&OURS.to_string())
        .expect("the partner's corridor to us");
    theirs.rate_ppb = 980_000_000;
    theirs.forwarding = true;
    let (partner_node, url) = partner_node(partner, 12, &honest).await;
    let (node, port) = start_solo(ours_at(10, &honest)).await;
    let client = reqwest::Client::new();
    let row = |listing: Value| listing.as_array().expect("a list")[0].clone();

    let before = row(get_json(&client, port, "/corridors").await);
    assert_eq!(before["partner"], PARTNER);
    assert_eq!(before["partner_rate_ppb"], Value::Null, "nothing until the service has read it");
    assert_eq!(before["partner_forwarding"], Value::Null);
    assert_eq!(before["forwarding"], false, "our own dial, the ledger's");
    assert_eq!(before["rate_ppb"], edet_state::corridor::RATE_ONE_PPB, "our own dial, the ledger's");

    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service_of(&node, &url, &lines);
    service.poll().await;
    let after = row(get_json(&client, port, "/corridors").await);
    assert_eq!(after["partner_rate_ppb"], 980_000_000u64, "{:?}", lines.lock().unwrap());
    assert_eq!(after["partner_forwarding"], true, "{after}");
    assert_eq!(after["rate_ppb"], edet_state::corridor::RATE_ONE_PPB, "our dial does not move with theirs");
    assert_eq!(after["forwarding"], false);
    let held = *node.partner_rates.lock().unwrap().get(PARTNER).expect("held");
    assert_eq!(held, crate::corridor::PartnerRate { rate_ppb: 980_000_000, forwarding: true, height: 12 });

    // Off a corridor that is not open here, whatever the node holds.
    let set_status = |node: &Arc<Node>, partner: &str, status| {
        let mut core = node.lock();
        core.replica
            .state
            .corridors
            .get_mut(&partner.to_string())
            .expect("the corridor")
            .status = status;
        core.moved();
    };
    set_status(&node, PARTNER, edet_state::types::CorridorStatus::Closed);
    assert_eq!(row(get_json(&client, port, "/corridors").await)["partner_rate_ppb"], Value::Null);
    assert_eq!(row(get_json(&client, port, "/corridors").await)["partner_forwarding"], Value::Null);
    set_status(&node, PARTNER, edet_state::types::CorridorStatus::Open);

    // The partner closed its side: a third attests no open corridor to us,
    // and the figure is forgotten.
    set_status(&partner_node, OURS, edet_state::types::CorridorStatus::Closed);
    service.poll().await;
    assert_eq!(row(get_json(&client, port, "/corridors").await)["partner_rate_ppb"], Value::Null);
    assert!(node.partner_rates.lock().unwrap().get(PARTNER).is_none());
}

/// **The service follows the partner's unit**: the partner re-denominated
/// (its `v_base` from 1,000.00 to 800.00), its validator attests the new
/// `/corridor/unit` at a later height, and the service submits the unsigned
/// `CorridorPartnerUnit`, which the ledger applies by dividing the rate by
/// the partner's factor; once applied, the same unit is no update.
///
/// Mutation that bites: drop the unit duty from `poll_one`; nothing is
/// queued.
#[tokio::test]
async fn corridor_service_follows_the_partners_unit() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let mut partner = chain(PARTNER);
    partner.params.v_base = 800.0;
    let (_partner, url) = partner_node(partner, 12, &honest).await;
    let mut ledger = ours_at(10, &honest);
    ledger.corridors.get_mut(&PARTNER.to_string()).expect("the corridor").rate_ppb =
        2 * edet_state::corridor::RATE_ONE_PPB;
    let node = build(solo_cfg(0), ledger.clone()).expect("a node");
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service(&node, &url, &lines);
    service.poll().await;
    let units: Vec<SignedTx> = {
        let core = node.lock();
        core.mempool
            .iter()
            .map(|(tx, _)| tx.clone())
            .filter(|tx| matches!(tx.tx, Tx::CorridorPartnerUnit { .. }))
            .collect()
    };
    assert_eq!(units.len(), 1, "{:?}", lines.lock().unwrap());
    assert!(units[0].signers.is_empty(), "permissionless");
    let mut applied = ledger;
    apply(&mut applied, units[0].tx.clone(), tx_id(), units[0].not_after_epoch, &[], 0)
        .expect("the ledger applies the unit the service read");
    let c = &applied.corridors[PARTNER];
    assert_eq!((c.partner_unit, c.unit_height, c.rate_ppb), (80_000, 12, 2_500_000_000));
}

/// **The service does not submit a unit the ledger would refuse for its
/// step**: the partner serves a `v_base` a tenth of the recorded one, far
/// outside the band a re-denomination is held to, and nothing is queued;
/// the line says why, with the code.
///
/// Mutation that bites: drop the `unit_step_holds` check from
/// `Service::unit`; the update is queued and the ledger refuses it.
#[tokio::test]
async fn corridor_service_does_not_follow_a_unit_outside_the_band() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let mut partner = chain(PARTNER);
    partner.params.v_base = 100.0;
    let (_partner, url) = partner_node(partner, 12, &honest).await;
    let ledger = ours_at(10, &honest);
    let node = build(solo_cfg(0), ledger).expect("a node");
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service(&node, &url, &lines);
    service.poll().await;
    let units = queued(&node, |tx| matches!(tx, Tx::CorridorPartnerUnit { .. }));
    assert!(units.is_empty(), "{units:?}");
    let said = lines
        .lock()
        .unwrap()
        .iter()
        .any(|l| l.contains("ET-COR-013") && l.contains("outside the band"));
    assert!(said, "{:?}", lines.lock().unwrap());
}

/// **A strong partner validator attesting the honest body at a stale
/// height does not stall the set or the unit.** Its answer, at height 0, at
/// or below what the ledger records, is set aside before the prefix is
/// chosen and named once; the newer answers clear the quorum without it and
/// the update lands. Both ask more than two thirds: five validators of
/// powers 3, 2, 2, 2, 2, the 3 stale, and the four 2s are more than two
/// thirds of 11 (with four, the three 2s are exactly two thirds of 9, which
/// no update clears with or without the stale one).
///
/// Mutation that bites: drop the `set_aside_stale` call from
/// `Service::evidence`; the prefix takes the strongest first, its height 0
/// is the evidence's, and both duties return without a word.
#[tokio::test]
async fn a_stale_strong_partner_validator_is_set_aside_and_the_unit_and_the_set_land() {
    let keys: Vec<SigningKey> = (0..5u8).map(|i| SigningKey::from_bytes(&[0x70 + i; 32])).collect();
    let recorded = |n: usize| -> Vec<(Key, u64)> {
        keys[..n]
            .iter()
            .enumerate()
            .map(|(i, k)| (k.verifying_key().to_bytes(), if i == 0 { 3 } else { 2 }))
            .collect()
    };
    let stale_line = |lines: &Arc<Mutex<Vec<String>>>, path: &str| {
        let k0 = hex32(&keys[0].verifying_key().to_bytes());
        lines
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l.contains(path) && l.contains("set aside") && l.contains(&k0))
            .count()
    };

    // The unit: the partner re-denominated, 1,000.00 to 800.00.
    let mut partner = chain(PARTNER);
    partner.params.v_base = 800.0;
    let (_nodes, urls) = partner_nodes(&partner, &keys, 0).await;
    let mut ledger = chain(OURS);
    open(&mut ledger, PARTNER, recorded(5));
    let node = build(solo_cfg(0), ledger.clone()).expect("a node");
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service_over(&node, urls, &lines);
    service.poll().await;
    service.poll().await;
    let units = queued(&node, |tx| matches!(tx, Tx::CorridorPartnerUnit { .. }));
    assert_eq!(units.len(), 1, "{:?}", lines.lock().unwrap());
    let mut applied = ledger;
    apply(&mut applied, units[0].tx.clone(), tx_id(), units[0].not_after_epoch, &[], 0).expect("the unit update lands");
    let c = &applied.corridors[PARTNER];
    assert_eq!((c.partner_unit, c.unit_height), (80_000, 12));
    assert_eq!(stale_line(&lines, "/corridor/unit"), 1, "named once: {:?}", lines.lock().unwrap());
    assert_eq!(stale_line(&lines, "/network/validators"), 1, "and once for the set: {:?}", lines.lock().unwrap());

    // The set: the partner's own three validators, read through five the
    // ledger records, three of which it keeps (a changed set is followed
    // where the recorded validators who attested it hold more than a
    // third of its power).
    let mut partner = chain(PARTNER);
    for (id, key) in keys[1..4].iter().enumerate() {
        partner.members.get_mut(&(id as u64)).expect("a founder").consensus_key = Some(key.verifying_key().to_bytes());
    }
    let (_nodes, urls) = partner_nodes(&partner, &keys, 0).await;
    let mut ledger = chain(OURS);
    open(&mut ledger, PARTNER, recorded(5));
    let node = build(solo_cfg(0), ledger.clone()).expect("a node");
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service_over(&node, urls, &lines);
    service.poll().await;
    let updates = queued(&node, |tx| matches!(tx, Tx::CorridorSetUpdate { .. }));
    assert_eq!(updates.len(), 1, "{:?}", lines.lock().unwrap());
    let mut applied = ledger;
    apply(&mut applied, updates[0].tx.clone(), tx_id(), updates[0].not_after_epoch, &[], 0)
        .expect("the set update lands");
    let c = &applied.corridors[PARTNER];
    assert_eq!((c.partner_set.clone(), c.partner_height), (set_of(&partner), 12));
    assert_eq!(stale_line(&lines, "/network/validators"), 1, "{:?}", lines.lock().unwrap());
}
