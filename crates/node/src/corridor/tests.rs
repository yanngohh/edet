//! Tests of the corridor service: the judgements, the assembly of a page, and the routes.

use std::sync::Mutex;
use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};

use edet_kernel::constants as k;
use edet_state::attest::attest_digest;
use edet_state::corridor::{
    height_min, verify_evidence_at, vouched_by_attesters, Quorum, SendRow, SendsPage, UnitBody, WireMirrorStatus,
    WireSendStatus, VALIDATORS_PATH,
};
use edet_state::errors::ET_COR_EVIDENCE;
use edet_state::types::{Evidence, Key};

use crate::block::hex32;

use super::judge::{any_on_page, pages_of};
use super::route::{entry_weight, DeepRouteCache, Weigh};
use super::*;

const PARTNER: &str = "edet-partner";

fn validators(n: usize) -> Vec<SigningKey> {
    (0..n).map(|i| SigningKey::from_bytes(&[i as u8 + 1; 32])).collect()
}

fn set_of(keys: &[SigningKey]) -> Vec<(Key, u64)> {
    keys.iter().map(|k| (k.verifying_key().to_bytes(), 1)).collect()
}

fn answer(sk: &SigningKey, height: u64, path: &str, nonce: &[u8; 16], body: &[u8]) -> Answer {
    let digest = attest_digest(PARTNER, height, "GET", path, nonce, body);
    Answer { height, key: sk.verifying_key().to_bytes(), signature: sk.sign(&digest).to_bytes(), body: body.to_vec() }
}

/// **Evidence is assembled from the attestations that signed one answer,
/// and a liar among them is named and does not spoil the rest.** Four
/// validators of one unit each: two of them, a half, are enough for a
/// send (more than a third) and not for a set (more than two thirds); one
/// of the four serving other bytes, another signing for a key it does
/// not hold, and a stranger's key are each set aside with the reason.
#[test]
fn evidence_is_the_attestations_of_one_answer_and_a_liar_is_named() {
    let keys = validators(4);
    let set = set_of(&keys);
    let (path, nonce) = ("/corridor/ours/send/0", [9u8; 16]);
    let body = br#"{"n":0}"#;
    let honest = |i: usize| answer(&keys[i], 5, path, &nonce, body);

    let ok = assemble(PARTNER, &set, path, &nonce, vec![honest(0), honest(1)], Quorum::Third).expect("a half");
    let height = edet_state::corridor::height_min(&ok);
    assert_eq!((height, ok.attestations.len(), ok.body.as_slice()), (Some(5), 2, body.as_slice()));

    // One of four is a quarter, which is not more than a third.
    let thin = assemble(PARTNER, &set, path, &nonce, vec![honest(0)], Quorum::Third).expect_err("a quarter");
    assert!(thin.reason.contains("1 of 4") && thin.reason.contains("more than a third"), "{thin}");
    let two = assemble(PARTNER, &set, path, &nonce, vec![honest(0), honest(1)], Quorum::TwoThirds);
    let why = two.expect_err("a half is not two thirds");
    assert_eq!(why.code, ET_COR_EVIDENCE);
    assert!(why.reason.contains("2 of 4") && why.reason.contains("more than two thirds"), "{why}");

    // Another body at the same height splits the attestations: the larger
    // group is taken, the liar is not a veto.
    let other = answer(&keys[2], 5, path, &nonce, br#"{"n":1}"#);
    let forged = Answer { signature: [7u8; 64], ..honest(3) };
    let stranger = answer(&SigningKey::from_bytes(&[99u8; 32]), 5, path, &nonce, body);
    let mixed =
        assemble(PARTNER, &set, path, &nonce, vec![honest(0), honest(1), other, forged, stranger], Quorum::Third)
            .expect("two of four agree");
    assert_eq!(mixed.attestations.len(), 2);

    // Nobody honest: the refusal carries the code the ledger would give
    // and every reason.
    let nobody =
        assemble(PARTNER, &set, path, &nonce, vec![Answer { signature: [7u8; 64], ..honest(0) }], Quorum::Third)
            .expect_err("a forged signature");
    assert_eq!(nobody.code, ET_COR_EVIDENCE);
    assert!(nobody.reason.contains("does not verify"), "{nobody}");
    let empty = assemble(PARTNER, &set, path, &nonce, vec![], Quorum::Third).expect_err("no answer");
    assert!(empty.reason.contains("no validator attested"), "{empty}");
}

/// **The evidence is the smallest that clears the quorum**, strongest
/// validators first: ten validators of one unit that all answer yield four
/// attestations for a send (a third is 3.33) and seven for a set (two thirds
/// is 6.67), not ten; and one validator holding more than a third alone
/// is the whole of a send's evidence.
///
/// Mutation that bites: keep the whole group in `assemble`; ten are carried.
#[test]
fn the_evidence_carries_the_smallest_prefix_that_clears_the_quorum() {
    let keys = validators(10);
    let set = set_of(&keys);
    let (path, nonce) = ("/corridor/ours/send/0", [4u8; 16]);
    let body = br#"{"n":0}"#;
    let all = || (0..10).map(|i| answer(&keys[i], 5, path, &nonce, body)).collect::<Vec<_>>();
    let third = assemble(PARTNER, &set, path, &nonce, all(), Quorum::Third).expect("a third");
    assert_eq!(third.attestations.len(), 4);
    let two_thirds = assemble(PARTNER, &set, path, &nonce, all(), Quorum::TwoThirds).expect("two thirds");
    assert_eq!(two_thirds.attestations.len(), 7);
    // Both are what the ledger takes.
    assert!(verify_evidence_at(PARTNER, &set, path, &third, Quorum::Third).is_ok());
    assert!(verify_evidence_at(PARTNER, &set, path, &two_thirds, Quorum::TwoThirds).is_ok());
    assert!(verify_evidence_at(PARTNER, &set, path, &third, Quorum::TwoThirds).is_err(), "and not more");

    // By power, strongest first: a validator holding 5 of 14 clears a third
    // by itself.
    let mut weighted = set.clone();
    weighted[3].1 = 5;
    let one = assemble(PARTNER, &weighted, path, &nonce, all(), Quorum::Third).expect("one heavy validator");
    assert_eq!(one.attestations.len(), 1);
    assert_eq!(one.attestations[0].0, weighted[3].0);
    // The attestations stay in key order, as the group gave them.
    let keys_in_order: Vec<Key> = third.attestations.iter().map(|a| a.0).collect();
    assert!(keys_in_order.windows(2).all(|w| w[0] < w[1]));
}

/// **Attestations at two heights over one body are one evidence**, each
/// carrying the height its node answered at: of four validators, one at
/// height 5 and one at height 6 is a quarter at each height and a half
/// together, which clears a third, and the ledger's own check takes it
/// with the smaller height as the one it compares. A body that differs is
/// never pooled, at any height, and a key heard twice keeps its higher
/// height.
///
/// Mutation that bites: group by height and body again; neither height
/// clears a third alone and the evidence is refused.
#[test]
fn attestations_at_two_heights_over_one_body_are_pooled() {
    let keys = validators(4);
    let set = set_of(&keys);
    let (path, nonce) = ("/corridor/ours/send/0", [1u8; 16]);
    let body = b"{}";
    let answers = vec![
        answer(&keys[0], 5, path, &nonce, body),
        answer(&keys[1], 6, path, &nonce, body),
        answer(&keys[2], 6, path, &nonce, b"{\"lie\":1}"),
    ];
    let e = assemble(PARTNER, &set, path, &nonce, answers, Quorum::Third).expect("a half over two heights");
    let heights: Vec<u64> = e.attestations.iter().map(|&(_, h, _)| h).collect();
    assert_eq!((height_min(&e), e.body.as_slice()), (Some(5), body.as_slice()));
    assert_eq!(heights.len(), 2);
    assert!(heights.contains(&5) && heights.contains(&6), "each at its own height: {heights:?}");
    let checked = verify_evidence_at(PARTNER, &set, path, &e, Quorum::Third).expect("the ledger's check");
    assert_eq!(checked.1, 5);

    // The liar's body at the same height is not pooled with the truth.
    let alone = vec![answer(&keys[0], 6, path, &nonce, body), answer(&keys[2], 6, path, &nonce, b"{\"lie\":1}")];
    let why = assemble(PARTNER, &set, path, &nonce, alone, Quorum::Third).expect_err("a quarter each");
    assert!(why.reason.contains("1 of 4"), "{why}");

    // One key twice for one body: its higher height stands.
    let twice = vec![
        answer(&keys[0], 5, path, &nonce, body),
        answer(&keys[0], 9, path, &nonce, body),
        answer(&keys[1], 7, path, &nonce, body),
    ];
    let e = assemble(PARTNER, &set, path, &nonce, twice, Quorum::Third).expect("two keys");
    assert_eq!(e.attestations.len(), 2);
    assert_eq!(height_min(&e), Some(7), "keys[0] counted at 9, not 5");

    // Between validators of equal power the later heights go in, so the
    // smallest height counted is as late as the answers allow.
    let three = vec![
        answer(&keys[0], 3, path, &nonce, body),
        answer(&keys[1], 8, path, &nonce, body),
        answer(&keys[2], 9, path, &nonce, body),
    ];
    let e = assemble(PARTNER, &set, path, &nonce, three, Quorum::Third).expect("two of three");
    assert_eq!((e.attestations.len(), height_min(&e)), (2, Some(8)), "the node three blocks back is left out");
}

/// **The partner's side of its corridor to us is what more than a third
/// of the recorded set attested, whatever else their bodies differ in.**
/// Four validators of one unit: two serving the same rate and dial in
/// different bytes (one node's row a send ahead, its own word beside it)
/// are a half and are taken, at the smaller of their heights; a liar
/// stating another rate is a quarter and is not, nor one stating the dial
/// the other way; one alone is refused; a third agreeing the corridor to
/// us is not open is `None`; a stranger, a bad signature and a row for
/// another corridor are set aside and named.
///
/// Mutation that bites: group by the bytes, as `assemble` does; the two
/// honest bodies differ and nothing clears a third.
#[test]
fn the_partners_rate_is_the_one_a_third_attested_whatever_the_bytes() {
    let keys = validators(4);
    let set = set_of(&keys);
    let (path, nonce) = (corridor_row_path("ours"), [3u8; 16]);
    let path = path.as_str();
    let row = |partner: &str, rate: u64, forwarding: bool, in_flight: u64, status: &str, word: Option<u64>| {
        serde_json::to_vec(&serde_json::json!({
            "partner": partner, "status": status, "rate_ppb": rate, "forwarding": forwarding,
            "sends_in_flight": in_flight, "partner_rate_ppb": word, "partner_forwarding": word.map(|_| true),
        }))
        .unwrap()
    };
    let honest = vec![
        answer(&keys[0], 9, path, &nonce, &row("ours", 980_000_000, true, 0, "open", None)),
        answer(&keys[1], 7, path, &nonce, &row("ours", 980_000_000, true, 1, "open", Some(1_000_000_000))),
        answer(&keys[2], 9, path, &nonce, &row("ours", 2_000_000_000, true, 0, "open", None)),
        answer(&keys[3], 9, path, &nonce, &row("ours", 980_000_000, false, 0, "open", None)),
    ];
    let seen = attested_rate(PARTNER, &set, path, &nonce, "ours", honest).expect("a half");
    assert_eq!(seen, Some(PartnerRate { rate_ppb: 980_000_000, forwarding: true, height: 7 }));

    let alone = vec![answer(&keys[2], 9, path, &nonce, &row("ours", 2_000_000_000, true, 0, "open", None))];
    let why = attested_rate(PARTNER, &set, path, &nonce, "ours", alone).expect_err("a quarter");
    assert!(why.reason.contains("1 of 4") && why.reason.contains("more than a third"), "{why}");

    let closed = vec![
        answer(&keys[0], 9, path, &nonce, &row("ours", 980_000_000, false, 0, "closed", None)),
        answer(&keys[1], 9, path, &nonce, &row("ours", 980_000_000, false, 0, "closed", None)),
    ];
    assert_eq!(attested_rate(PARTNER, &set, path, &nonce, "ours", closed), Ok(None));

    let stranger =
        answer(&SigningKey::from_bytes(&[99u8; 32]), 9, path, &nonce, &row("ours", 1, true, 0, "open", None));
    let forged =
        Answer { signature: [7u8; 64], ..answer(&keys[3], 9, path, &nonce, &row("ours", 1, true, 0, "open", None)) };
    let elsewhere = answer(&keys[2], 9, path, &nonce, &row("elsewhere", 7, true, 0, "open", None));
    let why =
        attested_rate(PARTNER, &set, path, &nonce, "ours", vec![stranger, forged, elsewhere]).expect_err("nobody");
    assert!(
        why.reason.contains("not in the recorded set")
            && why.reason.contains("does not verify")
            && why.reason.contains("\"elsewhere\""),
        "{why}"
    );
    assert_eq!(served_rate(b"not json", "ours").map_err(|_| ()), Err(()));
}

/// The unit a partner serves reads back, and another chain's, or a unit of
/// nothing, does not.
#[test]
fn a_served_unit_reads_and_refuses_another_chain_or_nothing() {
    let body =
        |chain: &str, v: u64| serde_json::to_vec(&UnitBody { chain_id: chain.into(), v_base_minor: v }).expect("json");
    assert_eq!(served_unit(&body(PARTNER, 80_000), PARTNER), Ok(80_000));
    assert!(served_unit(&body("edet-other", 80_000), PARTNER).is_err());
    assert!(served_unit(&body(PARTNER, 0), PARTNER).is_err());
    assert!(served_unit(b"{}", PARTNER).is_err());
}

/// The header the node serves reads back, and nothing malformed does.
#[test]
fn the_attestation_header_reads_back() {
    let key = hex32(&[3u8; 32]);
    let sig = "ab".repeat(64);
    assert_eq!(parse_attest(&format!("17.{key}.{sig}")), Some((17, [3u8; 32], [0xab; 64])));
    for bad in [
        format!("17.{key}"),
        format!("x.{key}.{sig}"),
        format!("17.{key}.{}", &sig[2..]),
        format!("17.{key}.{sig}.extra"),
        format!("17.{}.{sig}", &key[2..]),
    ] {
        assert_eq!(parse_attest(&bad), None, "{bad}");
    }
}

fn a_row(status: &str, day: u64) -> SendRow {
    SendRow {
        n: 3,
        sender: 2,
        beneficiary: hex32(&[5u8; 32]),
        amount_minor: 10_000,
        day,
        status: serde_json::from_value(serde_json::json!(status)).expect("a status"),
        route: Vec::new(),
        forwarded_from: None,
    }
}

/// **Mirror inside the wait, refuse at it, and say what cannot be done.**
/// The wait is `CORRIDOR_WAIT_DAYS` calendar days from the later of the
/// send's day and the day its number entered the window, inclusive at the
/// last one; a send the partner calls lost is refused at once; one it calls
/// settled is neither mirrored nor refused (the ledger would answer
/// `ET-COR-005`); **a send routed on past this ledger is a forward's
/// inside its wait, never a mirror's**, and refused at it. A page reads
/// back for its reader, server and start, and for nothing else.
///
/// Mutation that bites: drop the `lost` arm of `judge_row`; a lost send is
/// stuck and holds its place in the window for ever.
#[test]
fn a_row_is_mirrored_inside_the_wait_and_refused_at_it() {
    let day = 100;
    let mirrored = SendJudgement::Mirror { beneficiary: [5u8; 32], amount_minor: 10_000, day };
    assert_eq!(judge_row(&a_row("sent", day), day + k::CORRIDOR_WAIT_DAYS - 1, 0), Ok(mirrored));
    assert_eq!(judge_row(&a_row("sent", day), day + k::CORRIDOR_WAIT_DAYS, 0), Ok(SendJudgement::Refuse));
    // **From the day the number entered the window**: a send that waited
    // outside it behind a flood is still mirrored in a window of its own.
    let entered = day + 2;
    let mirrored = SendJudgement::Mirror { beneficiary: [5u8; 32], amount_minor: 10_000, day };
    assert_eq!(judge_row(&a_row("sent", day), day + k::CORRIDOR_WAIT_DAYS, entered), Ok(mirrored));
    assert_eq!(judge_row(&a_row("sent", day), entered + k::CORRIDOR_WAIT_DAYS, entered), Ok(SendJudgement::Refuse));
    assert!(matches!(
        judge_row(&a_row("refunded", day), day, 0),
        Ok(SendJudgement::Stuck(why)) if why.contains("refunded")
    ));
    // **A send the partner gave up is refused at once**, on its day, its
    // other fields unread: the shape a send pruned after its loss serves.
    assert_eq!(judge_row(&a_row("lost", day), day, 0), Ok(SendJudgement::Refuse));
    let pruned = SendRow {
        n: 3,
        sender: 0,
        beneficiary: String::new(),
        amount_minor: 0,
        day: 0,
        status: WireSendStatus::Lost,
        route: Vec::new(),
        forwarded_from: None,
    };
    assert_eq!(judge_row(&pruned, day, 0), Ok(SendJudgement::Refuse));
    let mut odd = a_row("sent", day);
    odd.beneficiary = "zz".into();
    assert!(judge_row(&odd, day, 0).is_err());
    // Routed on: a forward inside the wait, refused at it like any send.
    let mut routed = a_row("sent", day);
    routed.route = vec!["edet-far".into()];
    let forward =
        SendJudgement::Forward { beneficiary: [5u8; 32], amount_minor: 10_000, day, route: vec!["edet-far".into()] };
    assert_eq!(judge_row(&routed, day, 0), Ok(forward));
    assert_eq!(judge_row(&routed, day + k::CORRIDOR_WAIT_DAYS, 0), Ok(SendJudgement::Refuse));

    // The page: its reader, its server, its start, and not JSON.
    let page = |partner: &str, chain: &str, from: u64| {
        serde_json::to_vec(&SendsPage {
            partner: partner.into(),
            chain_id: chain.into(),
            protocol: edet_state::codec::PROTOCOL_VERSION,
            from,
            next_send: from + 1,
            sends: vec![a_row("sent", day)],
        })
        .expect("json")
    };
    assert_eq!(judge_page(&page("ours", PARTNER, 3), PARTNER, "ours", 3).map(|p| p.sends.len()), Ok(1));
    assert!(judge_page(&page("ours", PARTNER, 3), PARTNER, "ours", 4).is_err());
    assert!(judge_page(&page("elsewhere", PARTNER, 3), PARTNER, "ours", 3).is_err());
    assert!(judge_page(&page("ours", "edet-impostor", 3), PARTNER, "ours", 3).is_err());
    assert!(judge_page(b"not json", PARTNER, "ours", 3).is_err());
    // Served at another stamp: not read.
    let mut other: serde_json::Value = serde_json::from_slice(&page("ours", PARTNER, 3)).expect("json");
    other["protocol"] = serde_json::json!(edet_state::codec::PROTOCOL_VERSION - 1);
    let other = serde_json::to_vec(&other).expect("json");
    assert!(judge_page(&other, PARTNER, "ours", 3).is_err_and(|why| why.contains("stamp")));
}

/// **The line's unhandled numbers are read as runs**: consecutive numbers
/// are one page, numbers parted by fewer than `RUN_GAP` handled ones are
/// one page too (a row costs less than a read), and a wider gap starts
/// another.
#[test]
fn the_unhandled_numbers_are_read_as_runs() {
    assert_eq!(runs_of(&[]), vec![]);
    assert_eq!(runs_of(&[7]), vec![(7, 1)]);
    assert_eq!(runs_of(&[0, 1, 2]), vec![(0, 3)]);
    assert_eq!(runs_of(&[0, 1, 3]), vec![(0, 4)], "one handled number between: one page");
    assert_eq!(runs_of(&[0, 1, 2, 7, 8, 20]), vec![(0, 3), (7, 2), (20, 1)], "four between: another page");
    assert_eq!(runs_of(&[0, RUN_GAP]), vec![(0, RUN_GAP + 1)], "fewer than the gap between");
    assert_eq!(runs_of(&[0, 1 + RUN_GAP]), vec![(0, 1), (1 + RUN_GAP, 1)], "the gap itself parts them");
}

/// **A page of the partner's record of our line reads back** for its
/// reader, server and start, with the three statuses, and nothing else
/// does: another start, another chain, a status no ledger serves. Our
/// sends in flight are read in runs cut at the window.
#[test]
fn a_page_of_mirrors_reads_back_and_nothing_else_does() {
    let body = |chain: &str, from: u64, status: &str| {
        serde_json::to_vec(&serde_json::json!({
            "partner": "ours", "chain_id": chain, "from": from, "next_mirror": 1,
            "protocol": edet_state::codec::PROTOCOL_VERSION,
            "rows": [{ "n": from, "status": "mirrored" }, { "n": from + 1, "status": status }],
        }))
        .unwrap()
    };
    let page = judge_mirrors_page(&body(PARTNER, 3, "refused"), PARTNER, "ours", 3).expect("a page");
    let statuses: Vec<WireMirrorStatus> = page.rows.iter().map(|r| r.status).collect();
    assert_eq!(statuses, vec![WireMirrorStatus::Mirrored, WireMirrorStatus::Refused]);
    assert!(judge_mirrors_page(&body(PARTNER, 3, "pending"), PARTNER, "ours", 3).is_ok());
    assert!(judge_mirrors_page(&body(PARTNER, 3, "sent"), PARTNER, "ours", 3).is_err());
    assert!(judge_mirrors_page(&body(PARTNER, 3, "pending"), PARTNER, "ours", 4).is_err());
    assert!(judge_mirrors_page(&body("edet-impostor", 3, "pending"), PARTNER, "ours", 3).is_err());

    let w = k::CORRIDOR_WINDOW;
    let many: Vec<u64> = (0..w + 5).collect();
    assert_eq!(pages_of(&many), vec![(0, w), (w, 5)], "a run is cut at the window");
    assert_eq!(pages_of(&[2, 4, 40]), vec![(2, 3), (40, 1)]);
    assert!(any_on_page(&[5, 2_000], 0) && !any_on_page(&[w + 1], 0) && any_on_page(&[w + 1], 2));
}

#[test]
fn a_served_set_reads_and_leaves_out_what_has_no_power() {
    let a = hex32(&[1u8; 32]);
    let b = hex32(&[2u8; 32]);
    let body = serde_json::to_vec(&serde_json::json!({
        "chain_id": PARTNER,
        "validators": [{ "consensus_key": a, "power": 3 }, { "consensus_key": b, "power": 0 }],
    }))
    .unwrap();
    assert_eq!(served_set(&body, PARTNER), Ok(vec![([1u8; 32], 3)]));
    assert!(served_set(&body, "edet-other").is_err());
}

/// **A set served out of order is counted as the ledger counts it.** The
/// ledger sorts a served set before it asks whether the attesters vouch
/// for it; the service asks the same question to decide whether to submit,
/// and `vouched_by_attesters` searches the set by key, so an unsorted set
/// would miss an attester the ledger counts.
#[test]
fn an_unsorted_served_set_is_counted_as_the_ledger_counts_it() {
    let body = serde_json::to_vec(&serde_json::json!({
        "chain_id": PARTNER,
        "validators": [
            { "consensus_key": hex32(&[9u8; 32]), "power": 1 },
            { "consensus_key": hex32(&[5u8; 32]), "power": 1 },
            { "consensus_key": hex32(&[1u8; 32]), "power": 1 },
        ],
    }))
    .unwrap();
    let set = served_set(&body, PARTNER).expect("the set reads");
    assert_eq!(set, vec![([1u8; 32], 1), ([5u8; 32], 1), ([9u8; 32], 1)], "sorted by key, as the ledger records it");
    // Two of three attest: more than a third of the new set's power.
    let evidence = Evidence {
        path: VALIDATORS_PATH.to_string(),
        body,
        nonce: [0; 16],
        attestations: vec![([1u8; 32], 1, [0; 64]), ([9u8; 32], 1, [0; 64])],
    };
    assert!(vouched_by_attesters(&set, &evidence), "both attesters are in the set and counted");
}

/// **The client speaks https.** A partner that follows the runbook is
/// reached only through its TLS proxy, so a client built without TLS
/// could never read it. Against a listener that closes at once, an https
/// read fails in the handshake, never as a scheme the client cannot speak.
#[tokio::test]
async fn an_https_partner_is_read_over_tls() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("its address").port();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(1) {
            drop(stream);
        }
    });
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .expect("a client");
    let err = client
        .get(format!("https://127.0.0.1:{port}/head"))
        .send()
        .await
        .expect_err("nothing answers");
    let mut chain = format!("{err}");
    let mut source = std::error::Error::source(&err);
    while let Some(e) = source {
        chain.push_str(&format!(" / {e}"));
        source = e.source();
    }
    assert!(!err.is_builder() && !chain.contains("scheme is not http"), "the client speaks no TLS: {chain}");
}

#[test]
fn the_table_reads_and_refuses_what_cannot_be_run() {
    let ok: CorridorsConfig = serde_json::from_value(serde_json::json!({
        "poll_secs": 2,
        "partners": { "edet-b": ["http://127.0.0.1:7492", "https://partner.example:7401"] },
    }))
    .expect("a table");
    assert_eq!(ok.poll_secs, 2);
    assert!(ok.faults().is_empty());
    let default: CorridorsConfig = serde_json::from_value(serde_json::json!({})).expect("an empty table");
    assert!(default.is_empty() && default.poll_secs == 5);
    let bad: CorridorsConfig = serde_json::from_value(serde_json::json!({
        "partners": { "a/b": ["http://x"], "c": [], "d": ["ftp://x"] },
    }))
    .expect("a table");
    assert_eq!(bad.faults().len(), 3, "{:?}", bad.faults());
}

/// **A partner's own route search is read by the chains it names, and the
/// rates are the word of the most power.** Three validators of power 3, 1
/// and 1: the first two serve the same chains with different rates (one
/// reading, the heavier word wins), the third names another chain (a
/// reading of its own, not counted); this chain, the destination, the
/// partner itself, a chain no path carries and an entry that is itself
/// two deep are left out of the reading; a body for another destination
/// is set aside; a lone light validator clears nothing.
///
/// Mutation that bites: group by the bytes, and the two light validators
/// that quote different rates for the same chains are two readings of a
/// fifth each and clear nothing; take the lighter word, and the first
/// case answers 99 and 98.
/// **The deeper route cache is bounded in bytes, not only in answers.**
/// A hostile partner's attested answers can name hundreds of chains under
/// long ids, and the destinations are the reader's to choose: six hundred
/// such answers weigh more than the bound, and the cache keeps the newest
/// within it.
///
/// Mutation that bites: drop the bytes from `remember`'s bound (every
/// answer is kept, the count bound alone).
#[test]
fn the_deep_route_cache_is_bounded_in_bytes() {
    let cache: Mutex<DeepRouteCache> = Default::default();
    let heavy: Vec<DeepHop> = (0..300)
        .map(|i| DeepHop { next: format!("{i:0>64}"), next_rate_ppb: Some(1), onward_rate_ppb: Some(1) })
        .collect();
    let answers = 600;
    for n in 0..answers {
        Service::remember(&cache, (PARTNER.to_string(), format!("edet-to-{n}")), heavy.clone());
    }
    let kept = held(&cache);
    // Measured from the entries themselves, not from the running count.
    let measured: usize = kept
        .entries
        .iter()
        .map(|(k, (_, v))| {
            k.0.len() + k.1.len() + v.iter().map(|h| std::mem::size_of::<DeepHop>() + h.next.len()).sum::<usize>()
        })
        .sum();
    assert!(answers * heavy.weight() > ROUTE_CACHE_BYTES, "the probe must offer more than the bound");
    assert!(measured <= ROUTE_CACHE_BYTES, "{measured} bytes kept, bound {ROUTE_CACHE_BYTES}");
    assert!(kept.entries.len() < answers, "the oldest answers went");
    let newest = (PARTNER.to_string(), format!("edet-to-{}", answers - 1));
    assert!(kept.entries.contains_key(&newest), "the newest answer is kept");
    let recount: usize = kept.entries.iter().map(|(k, (_, v))| entry_weight(k, v)).sum();
    assert_eq!(kept.bytes, recount, "the running count is the entries' weight");
}

#[test]
fn a_partners_route_is_read_by_the_chains_it_names_and_the_heaviest_word() {
    let keys = validators(3);
    let set: Vec<(Key, u64)> = keys
        .iter()
        .zip([3u64, 1, 1])
        .map(|(k, power)| (k.verifying_key().to_bytes(), power))
        .collect();
    let (path, nonce, far) = ("/corridor/route?to=edet-far", [4u8; 16], "edet-far");
    let via = |chain: &str, next: Option<&str>, back: u64, onward: u64| {
        serde_json::json!({
            "partner": chain, "rate_ppb": 1_000_000_000u64, "partner_rate_ppb": back,
            "next": next, "onward_rate_ppb": onward,
        })
    };
    let body = |to: &str, entries: Vec<serde_json::Value>| {
        serde_json::to_vec(&serde_json::json!({ "to": to, "direct": false, "via": entries })).unwrap()
    };
    let heavy = body(
        far,
        vec![
            via("edet-n2", None, 22, 222),
            via("edet-n1", None, 11, 111),
            via("ours", None, 1, 1),
            via(far, None, 2, 2),
            via(PARTNER, None, 3, 3),
            via("a/b", None, 4, 4),
            via("edet-deep", Some("edet-x"), 5, 5),
        ],
    );
    let light = body(far, vec![via("edet-n1", None, 99, 999), via("edet-n2", None, 98, 998)]);
    let other = body(far, vec![via("edet-n3", None, 33, 333)]);
    let read = |answers: Vec<Answer>| attested_deep(PARTNER, &set, path, &nonce, "ours", far, answers);
    let hop = |next: &str, back: u64, onward: u64| DeepHop {
        next: next.to_string(),
        next_rate_ppb: Some(back),
        onward_rate_ppb: Some(onward),
    };

    let said = read(vec![
        answer(&keys[0], 5, path, &nonce, &heavy),
        answer(&keys[1], 5, path, &nonce, &light),
        answer(&keys[2], 5, path, &nonce, &other),
    ])
    .expect("four fifths named the same chains");
    assert_eq!(said, vec![hop("edet-n1", 11, 111), hop("edet-n2", 22, 222)], "the heaviest word, sorted");

    // A body for another destination is set aside, and the rest still clears.
    let astray = body("edet-else", vec![via("edet-n1", None, 1, 1)]);
    let rest = read(vec![answer(&keys[0], 5, path, &nonce, &heavy), answer(&keys[1], 5, path, &nonce, &astray)])
        .expect("three of five");
    assert_eq!(rest, said);

    // Two light validators naming the same chains at different rates are one reading.
    let twin = body(far, vec![via("edet-n1", None, 77, 777), via("edet-n2", None, 76, 776)]);
    let pair = read(vec![answer(&keys[1], 5, path, &nonce, &light), answer(&keys[2], 5, path, &nonce, &twin)])
        .expect("two of five, one reading");
    assert_eq!(pair.iter().map(|h| h.next.as_str()).collect::<Vec<_>>(), ["edet-n1", "edet-n2"]);

    // A reading with no chain at all is a reading: nobody there forwards.
    let none = body(far, Vec::new());
    assert_eq!(read(vec![answer(&keys[0], 5, path, &nonce, &none)]), Ok(Vec::new()));

    // One light validator is a fifth, which is not more than a third.
    let thin = read(vec![answer(&keys[2], 5, path, &nonce, &other)]).expect_err("a fifth");
    assert!(thin.reason.contains("1 of 5") && thin.reason.contains("more than a third"), "{thin}");
}
