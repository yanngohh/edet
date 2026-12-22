//! Tests of one account on one ledger: the address it was seated with, and a key a rotation
//! retired.

use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};

use edet_state::tx::Tx;
use edet_state::types::{Key, Party};
use edet_state::State;

use crate::block::{dev_secret, hex32, pubkey_of, sign_tx, tx_digest, DEV_CHAIN_ID};
use crate::serve::auth::{body_digest, viewer_auth_message};
use crate::serve::core::TX_BUCKET_CAPACITY;
use crate::serve::dev_genesis;
use crate::serve::pending::invite_message;
use crate::serve::views::pending;

use super::{
    get_json, keyed_open, next_nonce, now_secs, opened, post_json, purchase_from, sign_pending, start_solo,
    viewer_nonce, TEST_NOT_AFTER_EPOCH,
};

/// **What a guardian rotation writes** (`apply::rotate_finalize`): member
/// `id` signs with `new` from now on, and the keys it held are retired,
/// each still indexed to the account.
fn rotated(st: &mut State, id: u64, new: Key) {
    let m = st.members.get_mut(&id).expect("the member");
    let old = std::mem::replace(&mut m.keys, vec![new]);
    m.retired_keys.extend(old);
    st.key_index.insert(new, id);
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A read of `path` signed by `sk`, naming member `member` where one is
/// given and the key itself otherwise.
async fn read_as(
    client: &reqwest::Client,
    port: u16,
    path: &str,
    sk: &SigningKey,
    member: Option<u64>,
) -> reqwest::Response {
    let (ts, nonce) = (now_secs(), viewer_nonce());
    let sig = sk.sign(&viewer_auth_message(DEV_CHAIN_ID, "GET", path, &body_digest(b""), ts, &nonce));
    let req = client.get(format!("http://127.0.0.1:{port}{path}"));
    let req = match member {
        Some(id) => req.header("x-edet-viewer", id.to_string()),
        None => req.header("x-edet-viewer-key", hex32(&sk.verifying_key().to_bytes())),
    };
    req.header("x-edet-viewer-sig", hex(&sig.to_bytes()))
        .header("x-edet-viewer-ts", ts.to_string())
        .header("x-edet-viewer-nonce", nonce)
        .send()
        .await
        .expect("get")
}

/// The body of a read signed by `sk`, opened.
async fn read_open(client: &reqwest::Client, port: u16, path: &str, sk: &SigningKey, member: Option<u64>) -> Value {
    let res = read_as(client, port, path, sk, member).await;
    assert_eq!(res.status(), reqwest::StatusCode::OK, "{path}");
    opened(res, &sk.to_bytes()).await
}

/// A co-signature of `tx` by `sk`, for an entry wanting `required`.
fn cosign(sk: &SigningKey, tx: &Tx, nonce: [u8; 16], required: Value, min_sigs: usize) -> Value {
    let digest = tx_digest(DEV_CHAIN_ID, tx, &nonce, TEST_NOT_AFTER_EPOCH).expect("digest");
    json!({
        "tx": tx, "nonce": nonce, "not_after_epoch": TEST_NOT_AFTER_EPOCH,
        "required": required, "min_sigs": min_sigs,
        "signer": sk.verifying_key().to_bytes(),
        "signature": sk.sign(&digest).to_bytes().to_vec(),
    })
}

/// **A key a rotation retired still names its account, and signs
/// nothing; the account keeps the address it was seated with.** Member
/// 1 rotates off its first key. `/whois` of the retired key, of the new
/// one and of the address all name member 1, at the address derived from
/// the chain and the key it was SEATED with; a key with no row is answered
/// the address it will be given here (the pinned vector), to anybody. Its
/// detail and its row serve `retired_keys` beside `keys`, to a member and
/// not to an anonymous caller. A credential under the retired key is
/// refused, by key and by member alike, and the new key reads.
///
/// Mutations that bite: serve `address` from the first key it holds now
/// (the new key's address is served); resolve a key-addressed credential
/// by the key index alone (the retired key reads as member 1).
#[tokio::test]
async fn a_retired_key_names_its_account_and_reads_nothing_and_the_address_stays() {
    let mut st = dev_genesis(3);
    let old = pubkey_of(&dev_secret(1));
    let new = SigningKey::from_bytes(&[0xA1; 32]);
    let seated = st.members[&1].address.expect("a seated row has an address");
    assert_eq!(seated, State::address_of(DEV_CHAIN_ID, &old), "derived from the chain and the seating key");
    rotated(&mut st, 1, new.verifying_key().to_bytes());
    let (_node, port) = start_solo(st).await;
    let client = reqwest::Client::new();
    let member0 = SigningKey::from_bytes(&dev_secret(0));
    let address = edet_view::disclose::address_hex(&seated);

    for needle in [hex32(&old), hex32(&new.verifying_key().to_bytes()), address.clone()] {
        let who = read_open(&client, port, &format!("/whois/{needle}"), &member0, Some(0)).await;
        assert_eq!(who, json!({ "member": 1, "address": address }), "{needle}");
    }
    // A key with no row: the address it will be given on this chain,
    // answered to anybody (a function of the needle and the chain id).
    let fresh = get_json(&client, port, &format!("/whois/{}", "07".repeat(32))).await;
    assert_eq!(fresh, json!({ "member": null, "address": "0x143bfff97438ec89bfd6961207ead7571823648f" }));

    let detail = read_open(&client, port, "/member/1", &member0, Some(0)).await;
    assert_eq!(detail["address"], address, "the address survives the rotation");
    assert_eq!(detail["keys"], json!([hex32(&new.verifying_key().to_bytes())]));
    assert_eq!(detail["retired_keys"], json!([hex32(&old)]));
    let anonymous = get_json(&client, port, "/member/1").await;
    assert!(anonymous.get("keys").is_none() && anonymous.get("retired_keys").is_none(), "{anonymous}");
    assert_eq!(anonymous["address"], address);
    let rows = read_open(&client, port, "/members", &member0, Some(0)).await;
    let row = rows
        .as_array()
        .and_then(|r| r.iter().find(|m| m["id"] == 1).cloned())
        .expect("row 1");
    assert_eq!(row["retired_keys"], json!([hex32(&old)]), "{row}");

    let retired = SigningKey::from_bytes(&dev_secret(1));
    for claim in [None, Some(1)] {
        let res = read_as(&client, port, "/member/1", &retired, claim).await;
        assert_eq!(res.status(), reqwest::StatusCode::UNAUTHORIZED, "the retired key reads nothing ({claim:?})");
    }
    let mine = read_open(&client, port, "/member/1", &new, None).await;
    assert_eq!(mine["id"], 1, "the new key reads as the member");
}

/// **An envelope carrying a signature by a retired key is refused at the
/// ingress before any token is spent.** Member 1 rotated off its first
/// key; a thief who still holds it adds it to envelopes member 0 signs.
/// Capacity-many such envelopes are all answered `ET-ADM-005`, never the
/// bucket's refusal, and member 0 then gets an envelope of its own through
/// the same bucket, signed by the key member 1 signs with now.
///
/// Mutation that bites: drop the retired-key screen in
/// `NodeCore::submit`; the envelopes are queued and drain member 0's
/// bucket.
#[test]
fn a_retired_keys_signature_is_refused_before_a_token_is_spent() {
    let mut core = crate::serve::NodeCore::new(0, dev_genesis(3));
    core.freeze_limiters();
    let new = SigningKey::from_bytes(&[0xA1; 32]);
    rotated(&mut core.replica.state, 1, new.verifying_key().to_bytes());
    let sale = |amount: f64| Tx::Sale {
        seller: Party::Member(0),
        buyer: Party::Member(1),
        amount,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let capacity = TX_BUCKET_CAPACITY as u64;
    for n in 0..capacity + 2 {
        let stx = sign_tx(
            DEV_CHAIN_ID,
            sale(1.0 + n as f64),
            next_nonce(),
            TEST_NOT_AFTER_EPOCH,
            &[dev_secret(0), dev_secret(1)],
        )
        .expect("sign");
        assert_eq!(core.submit(stx), Err(edet_state::errors::ET_ADM_RETIRED_KEY));
    }
    let own = sign_tx(DEV_CHAIN_ID, sale(500.0), next_nonce(), TEST_NOT_AFTER_EPOCH, &[dev_secret(0), new.to_bytes()])
        .expect("sign");
    assert_eq!(core.submit(own), Ok(()), "member 0's bucket was never touched");
}

/// **The pending pool takes no signature of a retired key, and a
/// signature it took before the key was retired counts for nobody; a
/// retired key still NAMES its account.** A purchase member 0 opened for
/// member 1 to co-sign: the retired key's co-signature is refused and the
/// entry still waits on member 1, which completes it with its new key. A
/// three-party entry member 1 signed before its rotation waits on member 1
/// again after it. An entry whose slot names member 1 by its ORIGIN key
/// (what a pay code minted before the rotation carries) waits on member
/// 1, refuses the retired key, and is completed by the new key, and the
/// ingress takes it. An invitation signed by the retired key opens
/// nothing; one naming the new key and signed by it opens the newcomer's
/// purchase, and so does one naming the origin key and signed by the new
/// key.
///
/// Mutations that bite: resolve the signer by the key index alone in
/// `pending::signer_of` (the retired key completes the purchase); verify
/// the invitation under the key it names in `invited_by` (the retired
/// key's invitation opens it, the origin-named one signed by the new key
/// does not); compare slots by party alone (`pending::fills`, the origin
/// slot never fills).
#[tokio::test]
async fn the_pending_pool_refuses_a_retired_keys_signature_and_invitation() {
    let st = dev_genesis(3);
    // Signed by member 1's first key before its rotation: a three-party
    // entry, so it waits on member 2 too.
    let (node, port) = {
        let three = Tx::Sale {
            seller: Party::Member(0),
            buyer: Party::Member(1),
            amount: 5.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        };
        let (node, port) = start_solo(st.clone()).await;
        let client = reqwest::Client::new();
        let required = json!([{ "Member": 0u64 }, { "Member": 1u64 }, { "Member": 2u64 }]);
        let nonce = next_nonce();
        for i in [0u8, 1] {
            let sk = SigningKey::from_bytes(&dev_secret(i));
            let r = post_json(&client, port, "/pending/sign", &cosign(&sk, &three, nonce, required.clone(), 3)).await;
            assert_eq!((r["ok"].clone(), r["completed"].clone()), (json!(true), json!(false)), "{r}");
        }
        (node, port)
    };
    let new = SigningKey::from_bytes(&[0xA1; 32]);
    rotated(&mut node.lock().replica.state, 1, new.verifying_key().to_bytes());
    {
        let core = node.lock();
        let queue = pending(&core, 1, Some(1));
        assert_eq!(queue["awaiting_me"].as_array().map(Vec::len), Some(1), "waiting on member 1 again: {queue}");
        assert_eq!(queue["awaiting_me"][0]["signed_by"], json!([{ "Member": 0u64 }]), "{queue}");
    }

    let client = reqwest::Client::new();
    let tx = Tx::Sale {
        seller: Party::Member(0),
        buyer: Party::Member(1),
        amount: 7.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let required = json!([{ "Member": 0u64 }, { "Member": 1u64 }]);
    let nonce = next_nonce();
    let r = post_json(&client, port, "/pending/sign", &sign_pending(0, &tx, nonce, TEST_NOT_AFTER_EPOCH)).await;
    assert_eq!(r["completed"], false, "{r}");
    let retired = SigningKey::from_bytes(&dev_secret(1));
    let r = post_json(&client, port, "/pending/sign", &cosign(&retired, &tx, nonce, required.clone(), 2)).await;
    assert_eq!(r["ok"], false, "a retired key co-signs nothing: {r}");
    assert_eq!(
        pending(&node.lock(), 1, Some(1))["awaiting_me"].as_array().map(Vec::len),
        Some(2),
        "both entries still wait on member 1"
    );
    let r = post_json(&client, port, "/pending/sign", &cosign(&new, &tx, nonce, required, 2)).await;
    assert_eq!((r["completed"].clone(), r["queued"].clone()), (json!(true), json!(true)), "the new key does: {r}");

    // An invitation to buy from member 1, minted under each of its keys.
    let invite = |sk: &SigningKey| {
        let (key, not_after, nonce) = (sk.verifying_key().to_bytes(), now_secs() + 3600, next_nonce());
        let sig = sk.sign(&invite_message(DEV_CHAIN_ID, &key, not_after, &nonce));
        json!({ "key": key, "not_after_secs": not_after, "nonce": nonce, "signature": sig.to_bytes().to_vec() })
    };
    let newcomer = SigningKey::from_bytes(&[0xBF; 32]);
    let buyer = newcomer.verifying_key().to_bytes();
    let purchase = purchase_from(buyer, Party::Member(1), 10.0);
    let required = json!([{ "Member": 1u64 }, { "Key": buyer }]);
    let r = post_json(
        &client,
        port,
        "/pending/sign",
        &keyed_open(&newcomer, &purchase, next_nonce(), required.clone(), Some(invite(&retired))),
    )
    .await;
    assert_eq!(r["ok"], false, "an invitation signed by a retired key is void: {r}");
    let r = post_json(
        &client,
        port,
        "/pending/sign",
        &keyed_open(&newcomer, &purchase, next_nonce(), required.clone(), Some(invite(&new))),
    )
    .await;
    assert_eq!(r["ok"], true, "the new key's invitation opens it: {r}");
    // Naming the origin key, as a pay code minted before the rotation
    // does, and signed by the key member 1 signs with now.
    let origin = retired.verifying_key().to_bytes();
    let (not_after, inv_nonce) = (now_secs() + 3600, next_nonce());
    let sig = new.sign(&invite_message(DEV_CHAIN_ID, &origin, not_after, &inv_nonce));
    let named_by_origin =
        json!({ "key": origin, "not_after_secs": not_after, "nonce": inv_nonce, "signature": sig.to_bytes().to_vec() });
    let r = post_json(
        &client,
        port,
        "/pending/sign",
        &keyed_open(&newcomer, &purchase, next_nonce(), required, Some(named_by_origin)),
    )
    .await;
    assert_eq!(r["ok"], true, "an invitation naming the origin key, signed by a current one, opens it: {r}");

    // A slot naming member 1 by its origin key.
    let to_origin = Tx::Sale {
        seller: Party::Key(origin),
        buyer: Party::Member(0),
        amount: 3.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let slots = json!([{ "Key": origin }, { "Member": 0u64 }]);
    let nonce = next_nonce();
    let member0 = SigningKey::from_bytes(&dev_secret(0));
    let r = post_json(&client, port, "/pending/sign", &cosign(&member0, &to_origin, nonce, slots.clone(), 2)).await;
    assert_eq!((r["ok"].clone(), r["completed"].clone()), (json!(true), json!(false)), "{r}");
    {
        let core = node.lock();
        let queue = pending(&core, 1, Some(1));
        let waiting = queue["awaiting_me"].as_array().cloned().unwrap_or_default();
        assert!(waiting.iter().any(|e| e["required"] == slots), "it waits on member 1: {queue}");
    }
    let r = post_json(&client, port, "/pending/sign", &cosign(&retired, &to_origin, nonce, slots.clone(), 2)).await;
    assert_eq!(r["ok"], false, "the retired key names the slot and still signs nothing: {r}");
    let r = post_json(&client, port, "/pending/sign", &cosign(&new, &to_origin, nonce, slots, 2)).await;
    assert_eq!(
        (r["completed"].clone(), r["queued"].clone()),
        (json!(true), json!(true)),
        "a current key fills the slot its origin key names: {r}"
    );
}

/// **A purchase signed under a pass with a key a later rotation retired is
/// taken at the ingress.** Member 1 registers guardians 2 and 3 under the
/// shortest window, is read a pass in epoch 0 and buys from member 0 with no
/// node answering, signing with the key it holds. Its guardians move it onto
/// a new key in the same epoch, and the rotation is finalized when the window
/// runs out. Member 0 then sends the purchase inside its window: the node
/// takes it, and the ledger books it, member 0 holding the IOU. The same
/// purchase naming a pass read after the rotation was asked for is refused
/// (`ET-ADM-005`).
///
/// Fails today: the ingress refuses every envelope a retired key signed
/// (`ET-ADM-005`).
///
/// Mutation that bites: drop the offline buyer's exception from the
/// retired-key screen in `NodeCore::submit`; the purchase is refused
/// `ET-ADM-005`.
#[test]
fn a_purchase_signed_under_a_pass_with_a_key_a_later_rotation_retired_is_taken_at_the_ingress() {
    let mut core = crate::serve::NodeCore::new(0, dev_genesis(5));
    core.freeze_limiters();
    let new = SigningKey::from_bytes(&[0xA2; 32]);
    let fresh = new.verifying_key().to_bytes();
    let key = |i: u8| pubkey_of(&dev_secret(i));
    // One block a day up to `epoch`, as a live chain moves: a longer gap is
    // a halt, which the ledger does not count.
    let mut ids = 0u8;
    let mut step = |st: &mut State, tx: Tx, signers: &[Key], epoch: u64| {
        while st.epoch < epoch {
            let next = st.epoch_start(st.epoch + 1) + 60;
            st.begin_block(next);
        }
        ids += 1;
        let now = st.last_begin_secs;
        edet_state::apply(st, tx, [ids; 32], epoch + 30, signers, now).expect("applied");
    };
    let st = &mut core.replica.state;
    step(
        st,
        Tx::RegisterGuardians { member: 1, guardians: vec![2, 3], threshold: 2, veto_window_epochs: 30 },
        &[key(1)],
        0,
    );
    let pass_epoch = st.epoch;
    let top = st.members[&1].count.top();
    let purchase = Tx::Sale {
        seller: Party::Member(0),
        buyer: Party::Member(1),
        amount: 80.0,
        maturity_epochs: 30,
        arb: None,
        offline: Some(edet_state::types::OfflineTerms {
            pass_epoch,
            stretch: edet_state::types::Stretch { lo: top, hi: top },
        }),
    };
    let not_after = pass_epoch + edet_state::count::OFFLINE_WINDOW_EPOCHS;
    step(st, Tx::RotateRequest { member: 1, new_keys: vec![fresh] }, &[key(2), key(3), fresh], 0);
    step(st, Tx::RotateFinalize { member: 1 }, &[], 30);
    assert!(st.is_retired_key(&key(1)), "fixture: the key the buyer signed with is retired");

    let later = match purchase.clone() {
        Tx::Sale { seller, buyer, amount, maturity_epochs, arb, offline } => Tx::Sale {
            seller,
            buyer,
            amount,
            maturity_epochs,
            arb,
            offline: offline.map(|o| edet_state::types::OfflineTerms { pass_epoch: pass_epoch + 1, ..o }),
        },
        other => other,
    };
    let stx = sign_tx(DEV_CHAIN_ID, later, next_nonce(), not_after, &[dev_secret(1), dev_secret(0)]).expect("sign");
    assert_eq!(
        core.submit(stx),
        Err(edet_state::errors::ET_ADM_RETIRED_KEY),
        "under a pass read after the rotation was asked for, the key signs nothing"
    );
    let stx = sign_tx(DEV_CHAIN_ID, purchase.clone(), next_nonce(), not_after, &[dev_secret(1), dev_secret(0)])
        .expect("sign");
    assert_eq!(core.submit(stx), Ok(()), "the node takes it");
    let mut after = core.replica.state.clone();
    let row = after.next_contract;
    let now = after.last_begin_secs;
    assert_eq!(edet_state::apply(&mut after, purchase, [0xEE; 32], not_after, &[key(1), key(0)], now), Ok(()));
    assert_eq!((after.contracts[&row].debtor, after.contracts[&row].creditor), (1, 0), "member 0 holds the IOU");
}
