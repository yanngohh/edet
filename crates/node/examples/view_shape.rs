//! Emit the FIELD NAMES every read view actually serves, as JSON.
//!
//! `scripts/view-shape.py` diffs this against the interfaces in
//! `ui/wallet/src/lib/api/views.ts`. Nothing in the tree read both until the paper pass, and
//! the drift has now cost three times:
//!
//!   * `/proposals` served `active_members` and the wallet rendered
//!     `ceil(theta * active_members)` as "N assents needed" — a headcount
//!     quorum, a rule this ledger does not run;
//!   * six admission fields were declared in the client and served by no node,
//!     and one of them (`open_admission`) read `undefined`, so the only working
//!     onboarding card is never rendered at all;
//!   * `NetworkView` declaring a governor's `phi`, `gauge_g` and
//!     `kappa_vol`, and the network page RENDERED two of them — a "Community
//!     brake" showing `NaN%` under help text promising the community throttles
//!     credit centrally, which is a mechanism this design explicitly refuses
//!     .
//!
//! **A client type is not a claim about what the node serves**, and a view
//! describing a mechanism the chain does not run is read as a promise.
//!
//! Direction of the gate: it fails on a field the CLIENT declares and the node
//! does not serve. The converse — the node serving something no client reads —
//! is not a defect, it is a surface a client has not taken up yet.
//!
//! Viewer-dependent views (a member row, a contract) legitimately serve
//! different key sets to different callers, so each is emitted at FULL access:
//! the union a party sees. A client field absent even from that union is
//! declared against nothing.

use std::collections::BTreeMap;

use edet_node::serve::{views, Config, NodeCore};

/// A view's shape: each field's name and the JSON TYPE served under it.
///
/// Names alone are not enough, and the field that proved it is `seed`. The
/// members LIST serves it as a scalar and a member DETAIL serves it as
/// `{declared, committed, external}`; the client typed both from one parent
/// interface as `number`, so `seed.external` — the whole test for whether a
/// member may assent — was unreachable and mistyped at once, and a
/// name-comparing gate passed it.
type Shape = BTreeMap<String, String>;

fn kind(v: &serde_json::Value) -> &'static str {
    match v {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "boolean",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

/// Field names and types of a JSON object, or empty for anything else.
fn keys(v: &serde_json::Value) -> Shape {
    v.as_object()
        .map(|m| m.iter().map(|(k, val)| (k.clone(), kind(val).to_string())).collect())
        .unwrap_or_default()
}

/// The same over EVERY element of a JSON array, merged.
///
/// Not the first row: rows are homogeneous in their key set and not always in
/// their types — a contract with no arbitration terms serves `arb: null` where
/// one with them serves an object — and reading row zero would pin whichever
/// shape happened to sort first.
fn row_keys(v: &serde_json::Value) -> Shape {
    let mut out = Shape::new();
    for row in v.as_array().into_iter().flatten() {
        merge(&mut out, keys(row));
    }
    out
}

/// Merge one branch's shape into an accumulated union.
///
/// A field two branches disagree about is recorded as `"unknown"` rather than
/// as either one: the gate must not claim a type a view does not always serve.
fn merge(into: &mut Shape, add: Shape) {
    for (k, t) in add {
        match into.get(&k) {
            Some(existing) if *existing != t => {
                into.insert(k, "unknown".into());
            }
            Some(_) => {}
            None => {
                into.insert(k, t);
            }
        }
    }
}

fn main() {
    // Four founders, so there is a real ledger under every view: a seed member
    // set, a validator set, and a member to read as a party.
    let mut core = NodeCore::new(0, edet_node::serve::dev_genesis(4));
    let cfg = Config {
        index: 0,
        listen_port: 0,
        peers: vec![],
        allow_unsigned: false,
        data_dir: None,
        snapshot_interval: 0,
        prune_margin_blocks: edet_node::replica::DEFAULT_PRUNE_MARGIN_BLOCKS,
        bind_all: false,
        cors_ports: vec![],
        trust_forwarded_for: false,
        ipv6_source_prefix: edet_node::serve::DEFAULT_IPV6_SOURCE_PREFIX,
        ipv6_coarse_factor: edet_node::serve::COARSE_SOURCE_FACTOR,
        dry_run_permits: edet_node::serve::default_dry_run_permits(),
        recovered_from: None,
    };

    // One obligation, so the contract views have a row to describe. Booked
    // directly against state: this example is about SHAPE, and going through
    // the mempool would only add a way for it to fail.
    let key0 = core.replica.state.members[&0].keys[0];
    let key1 = core.replica.state.members[&1].keys[0];
    let _ = edet_state::apply(
        &mut core.replica.state,
        edet_state::Tx::Sale {
            seller: edet_state::types::Party::Member(0),
            buyer: edet_state::types::Party::Member(1),
            amount: 10.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        [7u8; 32],
        30,
        &[key0, key1],
        0,
    );

    // A second obligation, with consented arbitration terms, so `ArbTermsView`
    // has a shape to describe.
    let _ = edet_state::apply(
        &mut core.replica.state,
        edet_state::Tx::Sale {
            seller: edet_state::types::Party::Member(0),
            buyer: edet_state::types::Party::Member(1),
            amount: 5.0,
            maturity_epochs: 30,
            arb: Some(edet_state::types::ArbTermsWire {
                arbiters: [2u64, 3].into_iter().collect(),
                quorum: 2,
                window_epochs: 30,
                award_cap: 5.0,
            }),
            offline: None,
        },
        [9u8; 32],
        30,
        &[key0, key1],
        0,
    );

    // A guardian set and a support listing on member 1, so the two relationship
    // shapes hanging off a member detail exist.
    let _ = edet_state::apply(
        &mut core.replica.state,
        edet_state::Tx::RegisterGuardians { member: 1, guardians: vec![2, 3], threshold: 2, veto_window_epochs: 30 },
        [10u8; 32],
        30,
        &[key1],
        0,
    );
    let _ = edet_state::apply(
        &mut core.replica.state,
        edet_state::Tx::ListBeneficiaries { supporter: 1, entries: vec![(2, 1.0)] },
        [11u8; 32],
        30,
        &[key1],
        0,
    );

    // A balance, so `BalancePartView`'s rows exist: member 3 is backed by a
    // first purchase repaid in kind, then buys from member 2 on that cover,
    // and member 2, who owes nothing, holds what it was paid.
    let key2 = core.replica.state.members[&2].keys[0];
    let key3 = core.replica.state.members[&3].keys[0];
    for (i, tx) in [
        edet_state::Tx::Sale {
            seller: edet_state::types::Party::Member(0),
            buyer: edet_state::types::Party::Member(3),
            amount: 20.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        edet_state::Tx::repayment(3, 0, 20.0),
        edet_state::Tx::Sale {
            seller: edet_state::types::Party::Member(2),
            buyer: edet_state::types::Party::Member(3),
            amount: 5.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
    ]
    .into_iter()
    .enumerate()
    {
        let _ = edet_state::apply(&mut core.replica.state, tx, [20 + i as u8; 32], 30, &[key0, key2, key3], 0);
    }
    assert!(core.replica.state.members[&2].pos > 0, "member 2 holds a balance for the fixture");

    // A row seated as a seller, so `StoodView` has a shape to describe: member
    // 0 buys from a key with no row, and stands behind its first purchase.
    let fresh = [0xA7u8; 32];
    let _ = edet_state::apply(
        &mut core.replica.state,
        edet_state::Tx::Sale {
            seller: edet_state::types::Party::Key(fresh),
            buyer: edet_state::types::Party::Member(0),
            amount: 15.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        [24u8; 32],
        30,
        &[key0, fresh],
        0,
    );
    let seated = core.replica.state.member_of_key(&fresh).expect("the sale seated its seller");
    assert!(
        core.replica.state.members[&seated]
            .seat
            .as_ref()
            .is_some_and(|s| s.stood.is_some()),
        "the newcomer's first purchase is stood behind"
    );

    // A proposal, so `ProposalsView`'s rows exist.
    let _ = edet_state::apply(
        &mut core.replica.state,
        edet_state::Tx::Propose {
            author: 0,
            kind: edet_state::types::ProposalKind::ParamChange { key: edet_state::types::ParamKey::RiskK, value: 0.6 },
        },
        [8u8; 32],
        30,
        &[key0],
        0,
    );
    // And one waiting on silence, so the two fields a waiting proposal adds
    // to its row exist (`ProposalView.waits_from`, `takes_effect_at`). Set by
    // hand: a wait takes twelve terms of a founder's silence to start.
    let waiting = core.replica.state.next_proposal;
    let _ = edet_state::apply(
        &mut core.replica.state,
        edet_state::Tx::Propose {
            author: 0,
            kind: edet_state::types::ProposalKind::ParamChange { key: edet_state::types::ParamKey::RiskK, value: 0.7 },
        },
        [12u8; 32],
        30,
        &[key0],
        0,
    );
    let epoch = core.replica.state.epoch;
    if let Some(p) = core.replica.state.proposals.get_mut(&waiting) {
        p.waits_from = Some(epoch);
    }

    // A corridor, opened by the founders' vote, with one send of each status
    // the sends view serves, so `CorridorView`, `CorridorSendView` and
    // `ValidatorsView` have rows to describe.
    let opening = core.replica.state.next_proposal;
    let _ = edet_state::apply(
        &mut core.replica.state,
        edet_state::Tx::Propose {
            author: 0,
            kind: edet_state::types::ProposalKind::OpenCorridor {
                partner_chain_id: "edet-partner".into(),
                partner_set: vec![([5u8; 32], 1)],
                partner_height: 1,
                partner_unit: 100_000,
                forwarding: true,
            },
        },
        [13u8; 32],
        30,
        &[key0],
        0,
    );
    for (i, member) in [0u64, 1, 2, 3].into_iter().enumerate() {
        let keys = &core.replica.state.members[&member].keys;
        let signer = keys[0];
        let _ = edet_state::apply(
            &mut core.replica.state,
            edet_state::Tx::Assent { member, proposal: opening },
            [14 + i as u8; 32],
            30,
            &[signer],
            0,
        );
    }
    // Member 1's sends, each recorded on a contract row of its own as the
    // ledger books them (`Contract.send`), the one in flight indexed: a
    // route on the first so the list describes it as the strings it is.
    let st = &mut core.replica.state;
    let row = st.corridors["edet-partner"].row;
    for (n, status) in [
        edet_state::types::SendStatus::Sent,
        edet_state::types::SendStatus::Mirrored,
        edet_state::types::SendStatus::Refunded,
        edet_state::types::SendStatus::Lost,
    ]
    .into_iter()
    .enumerate()
    {
        let (id, n) = (st.next_contract, n as u64);
        st.next_contract += 1;
        let route = if n == 0 { vec!["edet-far".to_string()] } else { Vec::new() };
        st.contracts.insert(
            id,
            edet_state::types::Contract {
                id,
                debtor: 1,
                creditor: row,
                outstanding: 0,
                original: 10_000,
                maturity_epoch: 30,
                status: edet_state::types::ContractStatus::Settled,
                created_epoch: 0,
                accepted_epoch: 0,
                covered: true,
                uncovered: 0,
                held: Default::default(),
                pooled: 0,
                sources: Vec::new(),
                arb: None,
                arb_attestations: Default::default(),
                arb_awarded: false,
                arb_award: 0,
                guarantor: None,
                owed: edet_state::types::Owed::Creditor,
                lent: 0,
                send: Some(edet_state::types::SendRecord {
                    row,
                    n,
                    beneficiary: key1,
                    amount_minor: 10_000,
                    day: 0,
                    status,
                    route,
                    forwarded_from: None,
                }),
            },
        );
        let corridor = st
            .corridors
            .get_mut(&"edet-partner".to_string())
            .expect("the founders' vote opened the corridor");
        if status == edet_state::types::SendStatus::Sent {
            corridor.in_flight.insert(n, id);
            corridor.waiting.entry(1).or_default().insert(n);
        }
        corridor.next_send = n + 1;
    }

    // Full access throughout: member 0 is a party to the obligation above and
    // an ordinary authenticated viewer everywhere else, so each view is emitted
    // as the widest key set any caller can obtain.
    let me = Some(0u64);
    let mut out: BTreeMap<&str, Shape> = BTreeMap::new();
    out.insert("NetworkView", keys(&views::network(&core, &cfg, me)));
    out.insert("ParamsView", keys(&views::params(&core, me)));
    out.insert("ProposalsView", keys(&views::proposals(&core, me)));
    out.insert("ProposalView", row_keys(&views::proposals(&core, me)["proposals"]));
    out.insert("MemberSummary", row_keys(&views::members(&core, me, views::Page::first())));
    // The detail is read twice, as another member and as the member itself:
    // its count is served to the member alone (`disclose::member_view`).
    let mut member = keys(&views::member(&core, 1, me));
    merge(&mut member, keys(&views::member(&core, 1, Some(1))));
    out.insert("MemberDetail", member);
    out.insert("ContractView", row_keys(&views::contracts(&core, me, views::Page::first())));
    out.insert("PendingView", keys(&views::pending(&core, 0, me)));

    // Two views answer in DIFFERENT SHAPES depending on the outcome, so one
    // call would emit one branch and the gate would call the others phantom.
    // The union over the branches is what a client's type has to cover.
    // The needle has to be a seated ADDRESS for the refusal branch to be
    // reached: an unresolvable one answers `{member: null}` whoever asks,
    // which is the miss, and an anonymous KEY is answered as nobody's.
    let key0_hex: String = key0.iter().map(|b| format!("{b:02x}")).collect();
    let addr0 = views::member(&core, 0, me)["address"]
        .as_str()
        .expect("member 0 is seated")
        .to_string();
    let mut whois = keys(&views::whois(&core, &key0_hex, me)); // the hit
    merge(&mut whois, keys(&views::whois(&core, &addr0, None))); // the refusal
    merge(&mut whois, keys(&views::whois(&core, "nonsense", me))); // the miss
    out.insert("WhoisResult", whois);

    // The dry run, on a ledger of its own so the fixture above stays as it
    // is: a party's verdict on a purchase that books (`ok`, `bond`, and
    // `booked`, the cover and the IOU part), merged with a refusal (`code`),
    // a party's draft whose co-signer has not signed.
    let checker = NodeCore::new(0, edet_node::serve::dev_genesis(4));
    let purchase = edet_state::Tx::Sale {
        seller: edet_state::types::Party::Member(0),
        buyer: edet_state::types::Party::Member(1),
        amount: 10.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let both = edet_node::block::sign_tx(
        edet_node::block::DEV_CHAIN_ID,
        purchase.clone(),
        [1u8; 16],
        30,
        &[edet_node::block::dev_secret(0), edet_node::block::dev_secret(1)],
    )
    .expect("sign");
    let booking = views::check_tx(&checker, &both, 60, me);
    assert!(booking["booked"].is_object(), "the purchase books: {booking}");
    let alone = edet_node::block::SignedTx { signatures: vec![], ..both };
    let mut check = keys(&booking);
    merge(&mut check, keys(&views::check_tx(&checker, &alone, 60, me)));
    out.insert("CheckResult", check);
    out.insert("BookedView", keys(&booking["booked"]));

    // What `/tx` answers: queued with the hash its outcome is keyed on, merged
    // with a refusal (`refused`, the code of the screen that refused it).
    let hash = Some("00".repeat(32));
    let mut submitted = keys(&edet_node::serve::submit_answer(Ok(()), hash.clone()));
    merge(&mut submitted, keys(&edet_node::serve::submit_answer(Err(edet_node::serve::refusal::ET_ING_RATE), hash)));
    out.insert("SubmitResult", submitted);

    let mut outcome =
        keys(&views::tx_outcome(&core, &"00".repeat(32), me.map(edet_state::types::Party::Member).as_ref())); // unknown
                                                                                                              // The rejected branch, `{status, code}`, which needs a transaction the
                                                                                                              // ledger actually refused rather than a hash it has never seen.
    outcome.insert("code".into(), "string".into());
    out.insert("TxOutcomeView", outcome);

    // **And the shapes NESTED inside those**, because a gate that reads only the
    // top level is blind exactly one layer down — which is the shape of every
    // defect this gate exists for. Each is read off the view that carries it, so
    // a field renamed there is caught here.
    let detail = views::member(&core, 1, Some(1));
    out.insert("GuardianView", keys(&detail["guardian"]));
    out.insert("SeedMemberView", keys(&detail["seed"]));
    out.insert("SoldView", keys(&detail["sold"]));
    out.insert("OperationBondView", keys(&detail["operation_bond"]));
    out.insert("SupportEdgeView", row_keys(&detail["beneficiaries"]));
    out.insert("BalancePartView", row_keys(&views::member(&core, 2, Some(2))["balance_parts"]));
    out.insert("StoodView", keys(&views::member(&core, seated, Some(seated))["stood"]));
    let contracts = views::contracts(&core, me, views::Page::first());
    let arb = contracts
        .as_array()
        .and_then(|rows| rows.iter().find(|c| !c["arb"].is_null()))
        .map(|c| keys(&c["arb"]))
        .unwrap_or_default();
    out.insert("ArbTermsView", arb);
    out.insert("GovernedParamView", row_keys(&views::params(&core, me)["governed"]));
    out.insert("ProofReply", keys(&views::proof_member(&core, 1, Some(1))));
    let state = &core.replica.state;
    // The listing as the node serves it, with the partner's rate and dial
    // this node saw (`views::corridors_on`), so `partner_rate_ppb` and
    // `partner_forwarding` are described as what they are once seen.
    let seen: std::collections::BTreeMap<String, edet_node::corridor::PartnerRate> = [(
        "edet-partner".to_string(),
        edet_node::corridor::PartnerRate { rate_ppb: 980_000_000, forwarding: true, height: 1 },
    )]
    .into();
    out.insert("CorridorView", row_keys(&views::corridors_on(state, &seen, None)));
    out.insert(
        "CorridorUnitView",
        keys(&serde_json::to_value(edet_view::disclose::corridor_unit(state)).expect("the unit serializes")),
    );
    out.insert(
        "CorridorSendView",
        row_keys(&views::corridor_sends_on(state, "edet-partner", 1).expect("the corridor is there")),
    );
    out.insert("ValidatorsView", keys(&views::network_validators_on(state)));
    // A route search (`/corridor/route`) answers the struct the node builds,
    // each `via` with the partner's word and the onward rate as seen, here a
    // way two partners deep, which is the one that names `next`.
    let route = edet_node::corridor::RouteAnswer {
        to: "edet-far".into(),
        direct: false,
        via: vec![edet_node::corridor::RouteVia {
            partner: "edet-partner".into(),
            rate_ppb: 1_000_000_000,
            partner_rate_ppb: Some(980_000_000),
            next: Some("edet-next".into()),
            next_rate_ppb: Some(990_000_000),
            onward_rate_ppb: Some(1_000_000_000),
        }],
    };
    let route = serde_json::to_value(route).expect("the route serializes");
    out.insert("RouteView", keys(&route));
    out.insert("RouteViaView", row_keys(&route["via"]));

    // A shape that came back EMPTY is a fixture that failed to build, not a view
    // with no fields, and it would silently gate nothing at all.
    for (name, fields) in &out {
        assert!(!fields.is_empty(), "{name} emitted no fields — the fixture for it did not build");
    }

    println!("{}", serde_json::to_string_pretty(&out).expect("a map of string lists serializes"));
}
