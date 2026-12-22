//! Tests of the verified ingress: a transaction is accepted only with the signatures of the
//! keys it names, and each refusal says why.

use edet_state::tx::Tx;
use edet_state::types::Party;

use crate::block::{dev_secret, pubkey_of, sign_tx, SignedTx, DEV_CHAIN_ID};
use crate::serve::core::TX_BUCKET_CAPACITY;
use crate::serve::refusal::{ET_ING_DUPLICATE, ET_ING_RATE, ET_SIG_UNVERIFIED};
use crate::serve::{dev_genesis, submit};

use super::{
    free_listener, next_nonce, solo_cfg, start_on, start_solo, submit_tx, submit_tx_from, TEST_NOT_AFTER_EPOCH,
};

// --- the verified ingress ---------------------------------------------------

#[tokio::test]
async fn forged_and_unsigned_submissions_are_rejected() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();
    let tx = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 30.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };

    // A bare claim (correct keys, no signatures) must not queue.
    let claim = SignedTx {
        tx: tx.clone(),
        nonce: next_nonce(),
        not_after_epoch: TEST_NOT_AFTER_EPOCH,
        signers: vec![pubkey_of(&dev_secret(0)), pubkey_of(&dev_secret(1))],
        signatures: vec![],
    };
    let answer = submit_tx(&client, port, &claim).await;
    assert_eq!(answer["queued"], false, "unsigned claim was accepted");
    // Named as a signature refusal: the one screen the signature code names.
    assert_eq!(answer["refused"], ET_SIG_UNVERIFIED, "{answer}");

    // Signatures over a DIFFERENT transaction must not queue either.
    let other = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 999.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let mut forged = sign_tx(DEV_CHAIN_ID, other, next_nonce(), TEST_NOT_AFTER_EPOCH, &[dev_secret(0), dev_secret(1)])
        .expect("sign");
    forged.tx = tx.clone();
    let answer = submit_tx(&client, port, &forged).await;
    assert_eq!(answer["queued"], false, "signature over a different tx was accepted");
    assert_eq!(answer["refused"], ET_SIG_UNVERIFIED, "{answer}");

    // The properly signed transaction goes through, and names no refusal.
    let good =
        sign_tx(DEV_CHAIN_ID, tx, next_nonce(), TEST_NOT_AFTER_EPOCH, &[dev_secret(0), dev_secret(1)]).expect("sign");
    let answer = submit_tx(&client, port, &good).await;
    assert_eq!(answer["queued"], true, "valid signature was rejected");
    assert!(answer.get("refused").is_none(), "{answer}");
}

/// **`/tx` names the screen that refused an envelope**, beside `queued`
/// (`serve::refusal`): a signature that verifies against a key the ledger
/// names for nobody it claims to act for is the authorisation screen's
/// `ET-MEM-003`, the refusal the wallet showed as a bad signature on a
/// handset whose stale key signed as another member; the same envelope again
/// once queued is a duplicate, on its way, with the hash its outcome is
/// keyed on.
#[tokio::test]
async fn the_tx_answer_names_which_screen_refused() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();
    let tx = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 30.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };

    // Member 0's key signs alone where member 1 must sign too.
    let stale = sign_tx(DEV_CHAIN_ID, tx.clone(), next_nonce(), TEST_NOT_AFTER_EPOCH, &[dev_secret(0)]).expect("sign");
    let answer = submit_tx(&client, port, &stale).await;
    assert_eq!(answer["queued"], false, "{answer}");
    assert_eq!(answer["refused"], edet_state::errors::ET_MEM_NOT_SIGNER, "{answer}");
    assert!(answer["hash"].is_string(), "the hash rides beside a refusal too: {answer}");

    let good =
        sign_tx(DEV_CHAIN_ID, tx, next_nonce(), TEST_NOT_AFTER_EPOCH, &[dev_secret(0), dev_secret(1)]).expect("sign");
    let first = submit_tx(&client, port, &good).await;
    assert_eq!(first["queued"], true, "{first}");
    let again = submit_tx(&client, port, &good).await;
    assert_eq!(again["queued"], false, "{again}");
    assert_eq!(again["refused"], ET_ING_DUPLICATE, "{again}");
    assert_eq!(again["hash"], first["hash"], "the same outcome key: {again}");
}

/// **One envelope is queued once whatever order its signatures come in.**
/// `SignedTx::hash` covers the order the `(signer, signature)` pairs were
/// assembled in, which is nobody's signed intent: a co-signer holding both
/// signatures re-submitted the envelope reversed, and each spelling was queued,
/// gossiped and proposed, one applied and the rest cost block bytes and two
/// curve operations each. The reversed copy is answered `ET-ING-003`, at the
/// client door and at the peer's, and its hash is not the first's.
///
/// Mutation that bites: key `Mempool::admit` and `Mempool::holds` on `hash()`
/// alone; the reversed copy is queued.
#[tokio::test]
async fn an_envelope_reordered_is_a_duplicate_at_the_client_door_and_the_peer_door() {
    let (node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();
    let tx = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 30.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let good =
        sign_tx(DEV_CHAIN_ID, tx, next_nonce(), TEST_NOT_AFTER_EPOCH, &[dev_secret(0), dev_secret(1)]).expect("sign");
    let mut reversed = good.clone();
    reversed.signers.reverse();
    reversed.signatures.reverse();
    assert!(reversed.verify(DEV_CHAIN_ID), "the same signatures, in the other order, verify");
    assert_ne!(reversed.hash().expect("hash"), good.hash().expect("hash"), "the hash covers the order");
    assert_eq!(reversed.id(DEV_CHAIN_ID).expect("id"), good.id(DEV_CHAIN_ID).expect("id"));

    let first = submit_tx(&client, port, &good).await;
    assert_eq!(first["queued"], true, "{first}");
    let again = submit_tx(&client, port, &reversed).await;
    assert_eq!(again["queued"], false, "{again}");
    assert_eq!(again["refused"], ET_ING_DUPLICATE, "{again}");
    assert_eq!(submit(&node, reversed.clone()).await, Err(ET_ING_DUPLICATE), "the peer door takes the same path");
    assert_eq!(node.lock().mempool.len(), 1, "one entry, not two");
}

#[tokio::test]
async fn empty_signer_non_crank_txs_and_floods_are_rejected() {
    // An empty signer set only passes `SignedTx::verify` trivially — the
    // ingress gate (`driver::submit`) must still refuse it unless the
    // transaction is one of the deliberately permissionless cranks.
    // `trust_forwarded_for`, so the flood at the end of this test can carry a
    // source of its own per request and be refused by the per-signer bucket
    // rather than by the per-IP one in front of it. Nothing else in the node
    // reads that header — `reader_ip` is the rate limiter's alone.
    let (listener, port) = free_listener();
    let mut config = solo_cfg(port);
    config.trust_forwarded_for = true;
    let node = start_on(listener, config, dev_genesis(5)).await;
    node.lock().freeze_limiters();
    let client = reqwest::Client::new();

    // A bare, unsigned Sale (no signers claimed at all) must not queue,
    // even though `verify()` would pass an empty signer/signature pair.
    let bare = SignedTx {
        tx: Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 30.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        nonce: next_nonce(),
        not_after_epoch: TEST_NOT_AFTER_EPOCH,
        signers: vec![],
        signatures: vec![],
    };
    let answer = submit_tx(&client, port, &bare).await;
    assert_eq!(answer["queued"], false, "an empty-signer non-crank tx must be refused");
    assert_eq!(answer["refused"], ET_SIG_UNVERIFIED, "{answer}");

    // An empty-signer crank is legitimate and must queue. `RotateFinalize` on
    // a member that exists rather than `MarkExpired` on a contract that does
    // not: an envelope naming an unissued id is kept out of the mempool on its
    // own account, and this probe is about the signer rule.
    let crank = SignedTx {
        tx: Tx::RotateFinalize { member: 0 },
        nonce: next_nonce(),
        not_after_epoch: TEST_NOT_AFTER_EPOCH,
        signers: vec![],
        signatures: vec![],
    };
    assert_eq!(
        submit_tx(&client, port, &crank).await["queued"],
        true,
        "an empty-signer permissionless crank must still be accepted"
    );

    // Flood ONE signer identity with distinct, validly signed transactions:
    // the per-signer token bucket must refuse some of them.
    //
    // **What this probe measures has to be the node's limiter and not this
    // machine's speed**, so two things are taken out of the outcome:
    //
    //   * *The refill.* The bucket admits `TX_BUCKET_CAPACITY` at once plus
    //     `TX_BUCKET_REFILL_PER_SEC` for every second the flood takes, and a
    //     loaded box signs and posts two-signature envelopes in a debug build
    //     slower than that refill. The node's clock is frozen
    //     (`NodeCore::freeze_limiters`), so the bucket admits its capacity and
    //     nothing more, whatever the speed; the signing still happens before
    //     the flood, which goes out in overlapping waves and stops at the
    //     first refusal.
    //   * *The wrong bucket.* From one address the per-IP limiter is the
    //     tighter of the two (see `submit_tx_from`), so it refuses first and a
    //     `rejected > 0` counts its 429s — the per-signer bucket this test
    //     names could be absent and it would still pass. A source per request
    //     leaves the per-signer bucket alone in front, which is also the shape
    //     the bucket is FOR: one identity flooding from many addresses is
    //     exactly what a per-IP limit cannot see.
    const FLOOD: usize = 640;
    const WAVE: usize = 32;
    let flood: Vec<SignedTx> = (0..FLOOD as u64)
        .map(|i| {
            let tx = Tx::Sale {
                seller: Party::Member(3),
                buyer: Party::Member(2),
                amount: 1.0 + i as f64,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            };
            sign_tx(DEV_CHAIN_ID, tx, next_nonce(), TEST_NOT_AFTER_EPOCH, &[dev_secret(2), dev_secret(3)])
                .expect("sign")
        })
        .collect();

    let mut queued = 0usize;
    let mut refused = 0usize;
    let mut throttled = 0usize;
    let mut codes = std::collections::BTreeSet::new();
    for (w, wave) in flood.chunks(WAVE).enumerate() {
        let mut set = tokio::task::JoinSet::new();
        for (i, stx) in wave.iter().enumerate() {
            let (client, stx) = (client.clone(), stx.clone());
            // A source of its own per request: a fresh bucket every time, so
            // the per-IP limiter admits the whole flood and never stands in.
            let n = w * WAVE + i;
            let source = format!("10.0.{}.{}", n / 256, n % 256);
            set.spawn(async move { submit_tx_from(&client, port, &stx, &source).await });
        }
        while let Some(res) = set.join_next().await {
            let body = res.expect("submit task");
            match (body["queued"] == true, body["throttled"] == true) {
                (true, _) => queued += 1,
                (false, true) => throttled += 1,
                (false, false) => {
                    refused += 1;
                    codes.insert(body["refused"].as_str().unwrap_or("none").to_string());
                }
            }
        }
        if refused > 0 {
            break;
        }
    }
    let sent = queued + refused + throttled;

    assert_eq!(throttled, 0, "the flood was spread over {sent} sources and must never reach the per-IP limiter");
    let capacity = TX_BUCKET_CAPACITY;
    assert!(
        queued as f64 <= capacity,
        "the per-signer bucket admitted {queued} on a frozen clock, over its capacity of {capacity}"
    );
    assert!(
        refused > 0,
        "a flood from one signer was never refused by the per-signer bucket (queued={queued} of {sent})"
    );
    // And the answer names that bucket, never a signature.
    assert_eq!(
        codes.into_iter().collect::<Vec<_>>(),
        vec![ET_ING_RATE.to_string()],
        "every refusal names the signer's bucket"
    );
}
