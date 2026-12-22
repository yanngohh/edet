//! Tests of the seat commitment `/head` carries.

use edet_state::tx::Tx;
use edet_state::types::Party;

use crate::block::{dev_secret, sign_tx, DEV_CHAIN_ID};
use crate::serve::dev_genesis;

use super::{get_json, next_nonce, start_solo, submit_tx, TEST_NOT_AFTER_EPOCH};

// --- the seat commitment on /head ------------------------------------------

/// **`/head` says how many rows the seed carries and how many it has
/// seated.** A founder with a seed of 2,500 seats two strangers; the seats
/// hold two seat units of the seed, the ceiling is the seed over the seat
/// unit, and the room is what is left — the figure an operator reads when
/// nobody can onboard.
///
/// Mutation that bites: serve `committed` (the covered credit) in place of
/// `seat_committed`. Nothing here is covered, so the field reads 0.00
/// against the 20.00 two seats hold.
#[tokio::test]
async fn head_reports_the_seat_commitment_against_the_seed() {
    use edet_swarm::driver::Driver;
    use edet_swarm::keys::{fresh_key, member_key};

    let mut st = edet_state::State::default();
    let founder = st
        .add_seed_member(vec![member_key(0)], 2_500.0)
        .expect("a founding seed member");
    let mut d = Driver::new(st);
    for n in 0..2 {
        let k = fresh_key(7, n);
        d.apply(
            Tx::Sale {
                seller: Party::Member(founder),
                buyer: Party::Key(k),
                amount: 1.0,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            &[k, member_key(0)],
        )
        .expect("a founder seats a stranger");
    }
    let unit = d.st.params.seat_unit();

    let (_node, port) = start_solo(d.st).await;
    let client = reqwest::Client::new();
    let head = get_json(&client, port, "/head").await;
    assert_eq!(head["seed"], 2_500.0);
    assert_eq!(head["seats"], 2);
    assert_eq!(head["seat_committed"], 2.0 * unit);
    assert_eq!(head["seat_ceiling_rows"], (2_500.0 / unit) as u64);
    assert_eq!(head["seat_room_rows"], (2_500.0 / unit) as u64 - 2);
}

/// **A queued transaction returns the hash its outcome is keyed on.** The
/// wallet cannot reproduce `SignedTx::hash()` — it is over the consensus
/// encoding of the signed envelope — so without this a member saw "sent" and
/// never learned that a queued transaction was refused at commit.
#[tokio::test]
async fn a_queued_transaction_returns_the_hash_its_outcome_is_keyed_on() {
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
    let good =
        sign_tx(DEV_CHAIN_ID, tx, next_nonce(), TEST_NOT_AFTER_EPOCH, &[dev_secret(0), dev_secret(1)]).expect("sign");
    let res = submit_tx(&client, port, &good).await;
    assert_eq!(res["queued"], true);
    assert_eq!(
        res["hash"].as_str().expect("the hash rides beside `queued`"),
        crate::block::hex32(&good.hash().expect("hash")),
        "the same key `/tx/outcome/:hash` answers under"
    );
}
