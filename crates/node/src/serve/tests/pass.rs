//! The pass read over HTTP (`http::pass_read`, `crate::pass`): the member's own, signed
//! inside the answer, and recorded by the node that signed it.

use ed25519_dalek::{Signer, SigningKey};
use serde_json::Value;

use edet_state::count::Figures;

use crate::block::dev_secret;
use crate::pass::{verify, Pass};
use crate::serve::dev_genesis;

use super::{get_json, now_secs, opened, start_solo, unhex, viewer_headers};

/// `/pass/<id>` read under `member`'s credential, opened.
async fn read_pass(client: &reqwest::Client, port: u16, member: u8, id: u64) -> Value {
    let path = format!("/pass/{id}");
    let mut req = client.get(format!("http://127.0.0.1:{port}{path}"));
    for (k, v) in viewer_headers(u64::from(member), member, "GET", &path, now_secs()) {
        req = req.header(k, v);
    }
    opened(req.send().await.expect("get"), &dev_secret(member)).await
}

/// **A pass is its member's own read, and a seller verifies it with no
/// node**: the answer, sealed to the member, carries the pass's bytes, the
/// validator's key and its signature over them, and the bytes state the
/// ledger the node read: the member, its keys, the epoch, the pass life, its
/// count's top and ceiling. Another member and an anonymous caller are
/// refused, and a node that signs for no validator issues none. This is step
/// 2's anonymous-view probe rewritten for the pass the design reads.
///
/// Mutations that bite: sign the sealed answer rather than the pass's digest
/// in `pass_read` (the bytes do not verify); drop the own-read check in
/// `views::pass_draft` (another member is issued the pass).
#[tokio::test]
async fn a_pass_is_its_members_own_read_and_a_seller_verifies_it_with_no_node() {
    // Founder 1 is backed by founder 0, so its count reaches past its top.
    let mut genesis = dev_genesis(5);
    genesis.place_stake(0, 1, 500.0);
    let (node, port) = start_solo(genesis).await;
    let client = reqwest::Client::new();
    let unsigned = read_pass(&client, port, 1, 1).await;
    assert_eq!(unsigned["error"], "no pass: this node signs for no validator", "{unsigned}");

    let signer = SigningKey::from_bytes(&[9u8; 32]);
    let held = signer.clone();
    assert!(node
        .attestor
        .set(Box::new(move |_h, d| Some((held.verifying_key().to_bytes(), held.sign(d).to_bytes()))))
        .is_ok());

    let answer = read_pass(&client, port, 1, 1).await;
    let bytes = unhex(answer["pass"].as_str().expect("the pass's bytes"));
    let key: [u8; 32] = unhex(answer["key"].as_str().expect("the key")).try_into().expect("32 bytes");
    let signature: [u8; 64] = unhex(answer["signature"].as_str().expect("the signature"))
        .try_into()
        .expect("64");
    assert_eq!(key, signer.verifying_key().to_bytes(), "signed by the validator's key");
    let pass = verify(&bytes, &key, &signature).expect("a seller verifies it with nothing but the answer");

    let st = node.lock().replica.state.clone();
    let row = &st.members[&1];
    let figures = Figures::of(&st, &row.count);
    let want = Pass {
        chain_id: st.chain_id.clone(),
        member: 1,
        keys: row.keys.clone(),
        read_epoch: st.epoch,
        good_until: st.epoch + st.params.pass_life_epochs(),
        top: figures.top,
        ceiling: figures.ceiling(st.capacity_raw_minor(1)),
    };
    assert_eq!(pass, want, "the ledger as the node read it");
    assert!(pass.ceiling > pass.top, "a founder's count reaches past its top");

    let again = read_pass(&client, port, 1, 1).await;
    assert_eq!(again["pass"], answer["pass"], "the same ledger, the same bytes");

    let other = read_pass(&client, port, 2, 1).await;
    assert_eq!(other["error"], "forbidden: a pass is read by its own member", "{other}");
    let anonymous = get_json(&client, port, "/pass/1").await;
    assert_eq!(anonymous["error"], "forbidden: a pass is read by its own member", "{anonymous}");
}
