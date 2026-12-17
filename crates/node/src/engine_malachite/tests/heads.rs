//! Tests of the attested heads counted before a consensus log is moved aside.

use ed25519_dalek::SigningKey;

use crate::block::pubkey_of;
use crate::engine_malachite::heads::{tally_heads, HeadAnswer};

// --- a consensus log moved aside: the attested heads counted ----------

/// An answer to `GET /head` from `url`, attesting `at`, signed by the
/// consensus key `secret` over the nonce `signed`, the read having sent
/// `sent`.
fn head_from(url: &str, secret: [u8; 32], at: u64, sent: [u8; 16], signed: [u8; 16]) -> Result<HeadAnswer, String> {
    use ed25519_dalek::Signer as _;
    let body = format!("{{\"height\":{at}}}").into_bytes();
    let digest = crate::attest::attest_digest(crate::block::DEV_CHAIN_ID, at, "GET", "/head", &signed, &body);
    let key = SigningKey::from_bytes(&secret);
    let signature: String = key.sign(&digest).to_bytes().iter().map(|b| format!("{b:02x}")).collect();
    let header = format!("{at}.{}.{signature}", crate::block::hex32(&key.verifying_key().to_bytes()));
    Ok(HeadAnswer { url: url.to_string(), nonce: sent, attest: Some(header), body })
}

/// The dev set's `(consensus key, address, power)`, each of `powers`.
fn head_set(powers: &[u64]) -> Vec<(edet_state::types::Key, u64, u64)> {
    powers
        .iter()
        .enumerate()
        .map(|(i, &p)| (pubkey_of(&crate::block::dev_consensus_secret(i as u8)), i as u64, p))
        .collect()
}

/// **A log is moved aside only where validators holding more than a third
/// of the power attest a head at or past the height**, each counted once
/// by the key that signed: a quarter is not enough and a half is; exactly
/// a third is not (two of six, where "two peers" would say yes) and three
/// of six is; this node's own key, a key the set does not hold (a rotated
/// one), a second answer of one validator, an answer below the height, an
/// answer signed over another nonce than the read sent, one with no
/// attestation and one that never came are each a line and no power.
///
/// Mutation that bites: `>=` for `>` in `carries`: two of six moves the
/// log. Drop the `own` clause: this node counts itself. Drop `seen`: one
/// validator asked twice is a half. Drop the signature check: the answer
/// signed over another nonce counts. Drop the height clause: the answer
/// below the height counts.
#[test]
fn a_log_is_moved_aside_only_past_a_third_of_the_power_attesting_the_height() {
    let secret = crate::block::dev_consensus_secret;
    let n = [7u8; 16];
    let tally = |powers: &[u64], own: &[u8], answers: &[Result<HeadAnswer, String>]| {
        let own: Vec<_> = own.iter().map(|&i| pubkey_of(&secret(i))).collect();
        tally_heads(crate::block::DEV_CHAIN_ID, 5, &head_set(powers), &own, answers)
    };
    let equal = [1, 1, 1, 1];
    let one = tally(&equal, &[], &[head_from("a", secret(0), 5, n, n)]);
    assert_eq!((one.counted, one.total, one.carries()), (1, 4, false), "{:?}", one.lines);
    let two = tally(&equal, &[], &[head_from("a", secret(0), 5, n, n), head_from("b", secret(1), 9, n, n)]);
    assert_eq!((two.counted, two.carries()), (2, true), "{:?}", two.lines);

    let weighted = [1, 1, 1, 3];
    let third = tally(&weighted, &[], &[head_from("a", secret(0), 5, n, n), head_from("b", secret(1), 5, n, n)]);
    assert_eq!((third.counted, third.total, third.carries()), (2, 6, false), "exactly a third: {:?}", third.lines);
    let heavy = tally(&weighted, &[], &[head_from("d", secret(3), 6, n, n)]);
    assert_eq!((heavy.counted, heavy.carries()), (3, true), "{:?}", heavy.lines);

    let other = [9u8; 16];
    let none = tally(
        &equal,
        &[3],
        &[
            head_from("own", secret(3), 6, n, n),
            head_from("rotated", secret(7), 6, n, n),
            head_from("twice", secret(1), 6, n, n),
            head_from("twice-again", secret(1), 7, n, n),
            head_from("behind", secret(2), 4, n, n),
            head_from("replayed", secret(0), 6, n, other),
            Ok(HeadAnswer { url: "bare".into(), nonce: n, attest: None, body: Vec::new() }),
            Err("gone: connection refused".into()),
        ],
    );
    assert_eq!(
        (none.counted, none.carries()),
        (1, false),
        "only the first of the two answers counts: {:?}",
        none.lines
    );
    let line = |url: &str, says: &str| {
        assert!(
            none.lines.iter().any(|l| l.starts_with(&format!("{url}:")) && l.contains(says)),
            "{url}: {says}: {:?}",
            none.lines
        );
    };
    line("own", "this node's own key: not counted");
    line("rotated", "which the set this ledger names for height 5 does not hold");
    line("twice", "validator 1, power 1, attests height 6");
    line("twice-again", "validator 1 again: counted once");
    line("behind", "validator 2 attests height 4, below 5: not counted");
    line("replayed", "does not verify for the nonce this read sent");
    line("bare", "without an attestation");
    line("gone", "connection refused: not counted");
}
