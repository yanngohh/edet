//! Tests of the head, network, params and proposals views.

use serde_json::json;

use edet_state::apply;
use edet_state::types::{ContractStatus, Owed, ParamKey, Party};
use edet_view::disclose::{contract_view, param_key_str};

use crate::serve::core::NodeCore;
use crate::serve::views::members::member;
use crate::serve::views::{network, network_on, params, proposals, NetworkAggregates};
use crate::serve::{dev_genesis, Config, DEV_SEED};

use super::{head, insert_leg, past_the_grace, visibility_fixture};

#[test]
fn params_publishes_the_bond_schedule_constants() {
    let core = NodeCore::new(0, dev_genesis(5));
    let p = params(&core, None);
    let sp = &core.replica.state.params;
    // Public on purpose: a client cannot explain "free, covered by your
    // allowance" versus "reserves X" without the allowance size and the
    // release window, and both are constitutional constants applied
    // identically to every member.
    assert_eq!(p["bond_unit"].as_f64(), Some(sp.bond_unit()));
    assert_eq!(p["bond_free_allowance"].as_u64(), Some(u64::from(sp.bond_free_allowance)));
    assert_eq!(p["bond_release_epochs"].as_u64(), Some(sp.bond_release_epochs));
    assert_eq!(p["bond_forfeit_epochs"].as_u64(), Some(sp.bond_forfeit_epochs));
    // The seat unit beside the bond unit, and its dial in the clear, also
    // in `governed` with the range a vote moves it in.
    assert_eq!(p["seat_unit"].as_f64(), Some(sp.seat_unit()));
    assert_eq!(p["seat_fraction"].as_f64(), Some(sp.seat_fraction));
    let (min, max) = edet_state::params::Params::safe_range(ParamKey::SeatFraction);
    let row = p["governed"]
        .as_array()
        .and_then(|g| g.iter().find(|r| r["key"] == param_key_str(ParamKey::SeatFraction)))
        .unwrap_or_else(|| panic!("SeatFraction is governed: {p}"));
    assert_eq!(
        (row["value"].as_f64(), row["min"].as_f64(), row["max"].as_f64()),
        (Some(sp.seat_fraction), Some(min), Some(max))
    );
}

/// **The proposals view serves the measure the ledger applies** (§Governance):
/// the external seed as the denominator, and the share of it behind each
/// proposal as the numerator.
///
/// It served `active_members` until the seed became the weight, and the
/// client rendered `ceil(theta_adopt * active_members)` as "N assents
/// needed" — a headcount quorum, which is a rule this ledger has never run
/// at any point. A view describing a mechanism the chain does not have is
/// read as a promise, so this gate names the field that must not come back
/// as much as the two that must be there.
#[test]
fn the_proposals_view_reports_the_seed_and_never_a_headcount() {
    let mut core = NodeCore::new(0, dev_genesis(4));
    let seed = core.replica.state.external_seed();
    assert_eq!(seed, 4.0 * DEV_SEED, "four dev founders, each seeded by the ceremony");

    let key0 = core.replica.state.members[&0].keys[0];
    let kind = edet_state::types::ProposalKind::ParamChange { key: ParamKey::RiskK, value: 0.6 };
    edet_state::apply(&mut core.replica.state, edet_state::Tx::Propose { author: 0, kind }, [1u8; 32], 30, &[key0], 0)
        .expect("a founder may propose");

    let v = proposals(&core, None);
    assert_eq!(v["external_seed"].as_f64(), Some(seed), "the denominator is the ceremony, not the roll");
    assert!(v.get("active_members").is_none(), "a headcount must not reappear as the governance measure");
    assert_eq!(v["proposals"][0]["assented_seed"].as_f64(), Some(0.0), "proposing is not assenting");

    // One founder of four assents: a quarter of the seed, against a bar of
    // half. The view must say so in the units the rule is written in.
    edet_state::apply(
        &mut core.replica.state,
        edet_state::Tx::Assent { member: 0, proposal: 0 },
        [2u8; 32],
        30,
        &[key0],
        0,
    )
    .expect("a founder holds external seed, so they are in the electorate");
    // Written behind the node's copy, as no block writes: say so.
    core.moved();
    let v = proposals(&core, None);
    assert_eq!(v["proposals"][0]["assented_seed"].as_f64(), Some(seed / 4.0));
    assert_eq!(v["proposals"][0]["enacted"].as_bool(), Some(false));
    assert!(
        v["proposals"][0]["assented_seed"].as_f64().unwrap()
            < v["theta_adopt"].as_f64().unwrap() * v["external_seed"].as_f64().unwrap(),
        "and the client's own threshold arithmetic must agree with the ledger's refusal"
    );
}

/// **The proposals view weighs assents on the live roll**, as the ledger
/// does (`apply::governance_mass`): a founder whose levy debt has stood
/// past the franchise terms counts for its declaration less what it owes
/// back, and the denominator is the roll's live sum — or the progress a
/// wallet shows passes a bar the ledger refuses.
///
/// Mutation that bites: sum `seed_members` instead of `live_seed_minor`
/// in `disclose::proposals`; the assent reads 25,000.00 and the roll
/// 100,000.00.
#[test]
fn a_hollow_founders_assent_counts_for_its_live_seed_in_the_proposals_view() {
    let mut core = NodeCore::new(0, dev_genesis(4));
    let seed = DEV_SEED;
    let st = &mut core.replica.state;
    let grace = edet_kernel::constants::LEVY_FRANCHISE_TERMS * st.params.min_maturity_epochs;
    // Half of founder 0's seed, lent by the levy and unpaid past the grace.
    let half = edet_state::state::State::to_minor(seed) / 2;
    let id = st.next_contract;
    st.next_contract += 1;
    st.contracts.insert(
        id,
        edet_state::types::Contract {
            id,
            debtor: 0,
            creditor: 0,
            outstanding: half,
            original: half,
            maturity_epoch: 1,
            status: edet_state::types::ContractStatus::Expired,
            created_epoch: 0,
            accepted_epoch: 0,
            owed: edet_state::types::Owed::Levy,
            covered: false,
            uncovered: half,
            held: Default::default(),
            pooled: 0,
            sources: Vec::new(),
            guarantor: None,
            arb: None,
            arb_attestations: Default::default(),
            arb_awarded: false,
            arb_award: 0,
            lent: half,
            send: None,
        },
    );
    st.members.get_mut(&0).expect("founder 0").debt_out = half;
    st.epoch = 1 + grace + 1;
    assert_eq!(st.live_seed_minor(0), half, "half the declaration is live");
    let now = edet_kernel::constants::epoch_start(st.epoch);
    let window = st.epoch + 1;
    let (key0, key1) = (st.members[&0].keys[0], st.members[&1].keys[0]);
    let kind = edet_state::types::ProposalKind::ParamChange { key: ParamKey::RiskK, value: 0.6 };
    edet_state::apply(st, edet_state::Tx::Propose { author: 1, kind }, [3u8; 32], window, &[key1], now)
        .expect("a founder proposes");
    edet_state::apply(st, edet_state::Tx::Assent { member: 0, proposal: 0 }, [4u8; 32], window, &[key0], now)
        .expect("half a seed still votes");
    core.moved();
    let v = proposals(&core, None);
    assert_eq!(v["proposals"][0]["assented_seed"].as_f64(), Some(seed / 2.0), "the assent counts the live seed");
    assert_eq!(v["external_seed"].as_f64(), Some(4.0 * seed - seed / 2.0), "and the roll is the live roll");
}

/// **A waiting proposal says when its wait started and when it takes
/// effect**, three of the chain's terms on (`apply::takes_effect_at`),
/// to every reader alike: the wait is a fact about the roll. A proposal
/// that waits for nothing serves neither field; one enacted after a wait
/// serves when the wait started, its record, and no day to come.
///
/// Mutations that bite: serve `takes_effect_at` as `waits_from` plus one
/// term in `disclose::proposals`; the date is two terms early. Serve
/// `waits_from` only beside `takes_effect_at`; the enacted proposal says
/// nothing of its wait.
#[test]
fn a_waiting_proposal_serves_when_its_wait_started_and_when_it_takes_effect() {
    let mut core = NodeCore::new(0, dev_genesis(4));
    let st = &mut core.replica.state;
    let key0 = st.members[&0].keys[0];
    for (i, value) in [(0u8, 0.6), (1u8, 0.7), (2u8, 0.8)] {
        let kind = edet_state::types::ProposalKind::ParamChange { key: ParamKey::RiskK, value };
        edet_state::apply(st, edet_state::Tx::Propose { author: 0, kind }, [10 + i; 32], 30, &[key0], 0)
            .expect("a founder proposes");
    }
    st.epoch = 40;
    st.proposals.get_mut(&1).expect("the second proposal").waits_from = Some(40);
    let enacted = st.proposals.get_mut(&2).expect("the third proposal");
    enacted.waits_from = Some(5);
    enacted.enacted = true;
    let term = st.params.min_maturity_epochs;
    core.moved();
    let v = proposals(&core, None);
    let row = |id: u64| {
        v["proposals"]
            .as_array()
            .and_then(|rows| rows.iter().find(|r| r["id"] == id).cloned())
            .unwrap_or_else(|| panic!("proposal {id}: {v}"))
    };
    assert!(row(0).get("waits_from").is_none() && row(0).get("takes_effect_at").is_none(), "nothing waits");
    assert_eq!(row(1)["waits_from"].as_u64(), Some(40));
    assert_eq!(
        row(1)["takes_effect_at"].as_u64(),
        Some(40 + edet_kernel::constants::LEVY_FRANCHISE_TERMS * term),
        "three terms after its wait started"
    );
    assert_eq!(row(2)["waits_from"].as_u64(), Some(5), "an enacted proposal keeps the record that it waited");
    assert!(row(2).get("takes_effect_at").is_none(), "and has no day to come");
    assert_eq!(proposals(&core, Some(2)), v, "and every reader is served the same");
}
/// **The network view serves the model this ledger runs**: an external
/// seed, what is drawn on it and what fell to the uncovered tier — and no
/// activity gauge (`phi`), governor (`gauge_g`) or volatility term
/// (`kappa_vol`). This design has no community-wide brake on credit, by
/// decision (the paper §stability: a global multiplier is a second answer
/// to the question the cut answers), and **a view describing a mechanism
/// the chain does not run is read as a promise**: a client handed such a
/// field renders a throttle nobody applies. `just view-shape-check` gates
/// a client type against what `serve::views` serves; this names the fields
/// that must stay absent and the signals that must be present.
/// **A purchase paid in full from negative debt is a record, not a debt
/// that came good.** `contracts_paid` is what the community has seen come
/// good; a purchase that booked nothing adds nothing to it.
///
/// Mutation that bites: count `Owed::Paid` rows among the paid.
#[test]
fn contracts_paid_counts_debts_that_came_good_and_not_records() {
    let mut core = NodeCore::new(0, dev_genesis(4));
    let keys: Vec<edet_state::types::Key> = (0..4u64).map(|i| core.replica.state.members[&i].keys[0]).collect();
    core.replica.state.place_stake(0, 1, 100.0);
    let sale = |core: &mut NodeCore, seller: u64, buyer: u64, amount: f64, id: u8| {
        edet_state::apply(
            &mut core.replica.state,
            edet_state::Tx::Sale {
                seller: Party::Member(seller),
                buyer: Party::Member(buyer),
                amount,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            [id; 32],
            30,
            &[keys[seller as usize], keys[buyer as usize]],
            0,
        )
        .expect("a purchase");
    };
    sale(&mut core, 2, 1, 50.0, 51);
    let held = core.replica.state.members[&2].pos;
    assert!(held > 0, "the seller holds negative debt, the cover");
    sale(&mut core, 3, 2, edet_state::State::from_minor(held), 52);
    assert!(core.replica.state.contracts.values().any(|c| c.owed == Owed::Paid), "and paying with it left a record");
    let cfg = Config {
        index: 0,
        listen_port: 0,
        peers: vec![],
        allow_unsigned: false,
        data_dir: None,
        snapshot_interval: 0,
        prune_margin_blocks: crate::replica::DEFAULT_PRUNE_MARGIN_BLOCKS,
        bind_all: false,
        cors_ports: vec![],
        trust_forwarded_for: false,
        ipv6_source_prefix: crate::serve::DEFAULT_IPV6_SOURCE_PREFIX,
        ipv6_coarse_factor: crate::serve::COARSE_SOURCE_FACTOR,
        dry_run_permits: crate::serve::default_dry_run_permits(),
        recovered_from: None,
    };
    assert_eq!(network(&core, &cfg, None)["contracts_paid"].as_u64(), Some(0), "a record is not a debt that came good");
}

/// **The cured are counted among the paid, and on their own.** A debt
/// paid in full after it fell due is a debt that came good, and the view
/// says how many of the paid came good that way, so the defaults are read
/// beside the cures and not as the end of every debt that fell due.
///
/// Mutation that bites: count a settled row among the cured.
#[test]
fn contracts_cured_counts_the_paid_that_fell_due_unpaid_first() {
    let mut core = NodeCore::new(0, dev_genesis(4));
    let keys: Vec<edet_state::types::Key> = (0..4u64).map(|i| core.replica.state.members[&i].keys[0]).collect();
    for (seller, buyer, id) in [(2u64, 1u64, 61u8), (3, 1, 62), (3, 2, 63)] {
        edet_state::apply(
            &mut core.replica.state,
            edet_state::Tx::Sale {
                seller: Party::Member(seller),
                buyer: Party::Member(buyer),
                amount: 20.0,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            [id; 32],
            30,
            &[keys[seller as usize], keys[buyer as usize]],
            0,
        )
        .expect("a purchase");
    }
    let ids: Vec<u64> = core.replica.state.contracts.values().map(|c| c.id).collect();
    assert_eq!(ids.len(), 3, "three debts booked");
    for (id, status) in ids
        .iter()
        .zip([ContractStatus::Settled, ContractStatus::Cured, ContractStatus::Expired])
    {
        let row = core.replica.state.contracts.get_mut(id).expect("a row");
        row.status = status;
        // What the sweep writes beside an expired row: its debtor's open default.
        let (debtor, owed) = (row.debtor, row.outstanding);
        if status == ContractStatus::Expired {
            core.replica
                .state
                .members
                .get_mut(&debtor)
                .expect("its debtor")
                .rep
                .open_default = owed;
        }
    }
    let cfg = Config {
        index: 0,
        listen_port: 0,
        peers: vec![],
        allow_unsigned: false,
        data_dir: None,
        snapshot_interval: 0,
        prune_margin_blocks: crate::replica::DEFAULT_PRUNE_MARGIN_BLOCKS,
        bind_all: false,
        cors_ports: vec![],
        trust_forwarded_for: false,
        ipv6_source_prefix: crate::serve::DEFAULT_IPV6_SOURCE_PREFIX,
        ipv6_coarse_factor: crate::serve::COARSE_SOURCE_FACTOR,
        dry_run_permits: crate::serve::default_dry_run_permits(),
        recovered_from: None,
    };
    let view = network(&core, &cfg, None);
    assert_eq!(view["contracts_paid"].as_u64(), Some(2), "settled and cured are both paid");
    assert_eq!(view["contracts_cured"].as_u64(), Some(1), "one of them fell due unpaid first");
    assert_eq!(view["members_in_default"].as_u64(), Some(1), "and its debtor stands in default");
}

/// One purchase of 600 by member 3 from member 2, covered 300 on each of two
/// seed arcs (seed members 0 and 1), at the day after it falls due unpaid and
/// two terms on, when the seed members' legs fall due. With `paid_at_once`,
/// each seed member first sells 300 to member 4, so its balance pays its
/// share at the substitution: its leg is closed as it is written. The rule
/// is off (no carry, no levy) and φ is one, so the scene is the default
/// alone; member 4's purchases fall due after both readings.
fn a_default_across_two_arcs(paid_at_once: bool) -> [edet_state::State; 2] {
    use edet_swarm::driver::Driver;
    let key = |i: u8| crate::block::pubkey_of(&crate::block::dev_secret(i));
    let mut st = edet_state::State::default();
    st.params.stake_fraction = 1.0;
    st.params.lapse = false;
    st.add_seed_member(vec![key(0)], 1_000.0).expect("seed member");
    st.add_seed_member(vec![key(1)], 1_000.0).expect("seed member");
    let seller = st.new_account(vec![key(2)]);
    let buyer = st.new_account(vec![key(3)]);
    let other = st.new_account(vec![key(4)]);
    for (u, to) in [(0, buyer), (1, buyer), (0, other), (1, other)] {
        st.place_stake(u, to, 300.0);
    }
    st.begin_block(60);
    let mut d = Driver::new(st);
    let sale = |seller: u64, buyer: u64, amount: f64, maturity_epochs: u64| edet_state::Tx::Sale {
        seller: Party::Member(seller),
        buyer: Party::Member(buyer),
        amount,
        maturity_epochs,
        arb: None,
        offline: None,
    };
    if paid_at_once {
        for u in [0u8, 1] {
            d.ok(sale(u as u64, other, 300.0, 120), &[key(u), key(4)]);
        }
    }
    d.ok(sale(seller, buyer, 600.0, 30), &[key(2), key(3)]);
    let row =
        d.st.contracts
            .values()
            .find(|c| c.debtor == buyer)
            .expect("the purchase")
            .clone();
    let arcs = d.st.hold_of(&row).seed;
    assert!(row.covered && row.uncovered == 0 && arcs.len() == 2, "covered whole across both arcs: {arcs:?}");
    d.goto(row.maturity_epoch + 1);
    let after = d.st.clone();
    let legs: Vec<_> = after.contracts.values().filter(|c| c.debtor == c.creditor).cloned().collect();
    assert_eq!(legs.len(), 2, "a leg per seed member: {legs:?}");
    d.goto(legs.iter().map(|c| c.maturity_epoch).max().unwrap_or(0) + 1);
    [after, d.st]
}

/// **The record counts the members in default, and no leg.** One purchase
/// covered across two seed arcs defaults: the day after, its buyer is the one
/// member in default, though the book holds two pieces in default beside two
/// open legs; two terms on, the seed members whose legs fell due unpaid are
/// counted then, each once. A leg is no contract between two members: open
/// or in default it is counted neither open nor uncovered, and a share a
/// balance pays at the substitution (a leg closed as it is written) adds no
/// paid contract.
///
/// Mutations that bite: count the expired rows as the figure (the day after
/// reads 2, two terms on 4); count legs among the contracts again (the day
/// after reads 2 open and 2 uncovered, and the shares paid at once 2 paid).
#[test]
fn the_record_counts_members_in_default_and_no_leg() {
    let cfg = solo_cfg();
    let read = |st: &edet_state::State| {
        let v = network(&NodeCore::new(0, st.clone()), &cfg, None);
        ["members_in_default", "contracts_paid", "contracts_open", "uncovered_obligations"]
            .map(|f| v[f].as_u64().unwrap_or_else(|| panic!("`{f}` is served: {v}")))
    };
    let [after, on] = a_default_across_two_arcs(false);
    let expired =
        |st: &edet_state::State| st.contracts.values().filter(|c| c.status == ContractStatus::Expired).count();
    assert_eq!((expired(&after), expired(&on)), (2, 4), "the rows in default: two pieces, then their legs");
    assert_eq!(read(&after), [1, 0, 0, 0], "the day after: the buyer alone, and its seed members' legs nowhere");
    assert_eq!(read(&on), [3, 0, 0, 0], "two terms on: each seed member whose leg fell due, once");

    let [after, on] = a_default_across_two_arcs(true);
    assert!(
        after
            .contracts
            .values()
            .filter(|c| c.debtor == c.creditor)
            .all(|c| c.status == ContractStatus::Settled),
        "both shares paid at once"
    );
    assert_eq!(read(&after), [1, 0, 2, 0], "no paid contract: member 4's two purchases are what is open");
    assert_eq!(read(&on), [1, 0, 2, 0], "and nobody's leg falls due");
}

#[test]
fn the_network_view_reports_the_seed_and_never_a_governor() {
    let core = NodeCore::new(0, dev_genesis(4));
    let cfg = Config {
        index: 0,
        listen_port: 0,
        peers: vec![],
        allow_unsigned: false,
        data_dir: None,
        snapshot_interval: 0,
        prune_margin_blocks: crate::replica::DEFAULT_PRUNE_MARGIN_BLOCKS,
        bind_all: false,
        cors_ports: vec![],
        trust_forwarded_for: false,
        ipv6_source_prefix: crate::serve::DEFAULT_IPV6_SOURCE_PREFIX,
        ipv6_coarse_factor: crate::serve::COARSE_SOURCE_FACTOR,
        dry_run_permits: crate::serve::default_dry_run_permits(),
        recovered_from: None,
    };
    let v = network(&core, &cfg, None);

    // `declared_seed` sits with the governor terms for the same reason:
    // it describes a quantity the ledger does not have. Every declaration
    // is ceremony-seated, so the declared total IS the external seed, and
    // serving both invites a reader to look for a gap between them that
    // cannot exist.
    for gone in ["phi", "gauge_g", "kappa_vol", "declared_seed"] {
        assert!(v.get(gone).is_none(), "a view of a mechanism the chain does not run: `{gone}`");
    }
    for honest in
        ["seed_members", "covered_credit", "external_seed", "seed_headroom", "utilisation", "uncovered_obligations"]
    {
        assert!(v.get(honest).is_some(), "the network view must serve `{honest}`");
    }
    // Nothing is drawn on a fresh ledger, so the ceiling is idle rather
    // than throttled — the distinction the deleted card could not make.
    assert_eq!(v["covered_credit"].as_f64(), Some(0.0));
    assert_eq!(v["utilisation"].as_f64(), Some(0.0));
    assert_eq!(v["external_seed"].as_f64(), Some(4.0 * DEV_SEED));
}

/// **The operator's gossip peers reach a validator and nobody else.** They
/// are the other validators' client URLs as this operator configured them,
/// which no wallet reads — a wallet takes a network's nodes from its own
/// declaration, never from a node — so an anonymous caller, a party to
/// every row and an unrelated member are served no `peers`, and a
/// validator is.
///
/// Mutation that bites: serve `cfg.peers` to every caller again; the
/// anonymous read names the peer URLs.
#[test]
fn the_network_names_its_gossip_peers_to_a_validator_alone() {
    let (core, _c) = visibility_fixture();
    let mut cfg = solo_cfg();
    cfg.peers = vec!["http://10.0.0.7:7001".into(), "http://10.0.0.8:7001".into()];
    for viewer in [None, Some(0), Some(2)] {
        let v = network(&core, &cfg, viewer);
        assert!(v.get("peers").is_none(), "{viewer:?} is served the operator's peers: {v}");
        assert!(v.get("validator_set").is_some(), "{viewer:?} is still served the network: {v}");
    }
    let v = network(&core, &cfg, Some(3));
    assert_eq!(v["peers"], json!(cfg.peers), "a validator is served them: {v}");
}

/// **`/network` serves the days the chain did not run**, to every
/// caller: each halt as the first ledger epoch after it and the days
/// paused in all by then, what a wallet dates every maturity through. A
/// chain that never halted serves none.
///
/// Mutation that bites: serve each halt's own days in place of the total;
/// the second entry reads seven.
#[test]
fn the_network_serves_each_halt_with_the_days_paused_by_then() {
    let (core, _c) = visibility_fixture();
    let cfg = solo_cfg();
    assert_eq!(network(&core, &cfg, None)["pauses"], json!([]), "a chain that never halted");
    let mut st = core.replica.state.clone();
    let day = |st: &edet_state::State| edet_kernel::constants::epoch_at(st.last_begin_secs);
    st.begin_block(st.epoch_start(1));
    st.begin_block(edet_kernel::constants::epoch_start(day(&st) + 4));
    let first = st.epoch;
    st.begin_block(st.epoch_start(first + 1));
    st.begin_block(edet_kernel::constants::epoch_start(day(&st) + 8));
    let second = st.epoch;
    let core = NodeCore::new(0, st);
    for viewer in [None, Some(2), Some(3)] {
        assert_eq!(
            network(&core, &cfg, viewer)["pauses"],
            json!([{ "from_epoch": first, "days": 3 }, { "from_epoch": second, "days": 10 }]),
            "{viewer:?}"
        );
    }
}

/// **`/network` says what a recovered chain was recovered from**, to
/// every caller, and `null` on a chain a ceremony founded.
#[test]
fn the_network_serves_the_chain_a_recovery_copied() {
    let (core, _c) = visibility_fixture();
    let mut cfg = solo_cfg();
    assert_eq!(network(&core, &cfg, None)["recovered_from"], json!(null), "a chain a ceremony founded");
    cfg.recovered_from =
        Some(crate::serve::RecoveredFrom { chain_id: "edet-old".into(), height: 41, app_hash: [0xab; 32], day: 20734 });
    for viewer in [None, Some(2), Some(3)] {
        assert_eq!(
            network(&core, &cfg, viewer)["recovered_from"],
            json!({ "chain_id": "edet-old", "height": 41, "app_hash": "ab".repeat(32), "day": 20734 }),
            "{viewer:?}"
        );
    }
}

/// **A sealed chain's aggregates are sealed like its rows.** A covered
/// obligation commits exactly its covered part, so an exact
/// `covered_credit` read on both sides of a block is the figure the
/// anonymous `/contracts` row rounds to a power of two; and `utilisation`
/// floored to a whole percent of the EXACT total is a finer step than that
/// bucket wherever a hundredth of the seed is below it — 1,000 of a
/// 100,000 seed — so it read a single trade to within the step. Derived
/// from the bucket instead, the ratio moves only where the bucket moves.
/// The view is the same for every caller, a validator included; on an open
/// chain both are exact.
///
/// Mutation that bites: floor the exact use to a whole percent again; the
/// second purchase below, which crosses a whole percent inside the bucket,
/// moves the ratio.
#[test]
fn a_sealed_chains_network_aggregates_do_not_unseal_a_covered_amount() {
    let cfg = Config {
        index: 0,
        listen_port: 0,
        peers: vec![],
        allow_unsigned: false,
        data_dir: None,
        snapshot_interval: 0,
        prune_margin_blocks: crate::replica::DEFAULT_PRUNE_MARGIN_BLOCKS,
        bind_all: false,
        cors_ports: vec![],
        trust_forwarded_for: false,
        ipv6_source_prefix: crate::serve::DEFAULT_IPV6_SOURCE_PREFIX,
        ipv6_coarse_factor: crate::serve::COARSE_SOURCE_FACTOR,
        dry_run_permits: crate::serve::default_dry_run_permits(),
        recovered_from: None,
    };
    let read = |st: &edet_state::State, viewer: Option<u64>| {
        let v = network(&NodeCore::new(0, st.clone()), &cfg, viewer);
        (v["covered_credit"].as_f64().unwrap(), v["utilisation"].as_f64().unwrap())
    };
    // Covered purchases by member 0 from member 2, at the given policy:
    // the ledger before them and after each.
    let book = |seal: f64, amounts: &[f64]| {
        let mut st = dev_genesis(4);
        st.params.seal_amounts = seal;
        st.place_stake(1, 0, 5_000.0);
        st.begin_block(60);
        let (debtor, creditor) = (st.members[&0].keys[0], st.members[&2].keys[0]);
        let mut states = vec![st.clone()];
        for (i, &amount) in amounts.iter().enumerate() {
            apply(
                &mut st,
                edet_state::Tx::Sale {
                    seller: Party::Member(2),
                    buyer: Party::Member(0),
                    amount,
                    maturity_epochs: 30,
                    arb: None,
                    offline: None,
                },
                [3 + i as u8; 32],
                30,
                &[debtor, creditor],
                60,
            )
            .expect("accept");
            assert!(st.contracts.values().all(|c| c.covered), "the stake carries it");
            states.push(st.clone());
        }
        states
    };
    // A whole percent of this seed is 1,000. 1,100 covered; then 900 more,
    // 2,000, across a whole percent and inside the bucket of 2,048; then
    // 100 more, 2,100, across the bucket's edge.
    let states = book(1.0, &[1_100.0, 900.0, 100.0]);
    assert_eq!(states[3].external_seed(), 100_000.0);
    let whole_percent = |st: &edet_state::State| (st.utilisation() * 100.0).floor();
    assert_eq!((whole_percent(&states[1]), whole_percent(&states[2])), (1.0, 2.0), "the exact use crosses one");
    let c = states[1].contracts.values().next().cloned().expect("contract");
    assert_eq!(contract_view(&c, &states[1], None)["original"].as_f64(), Some(2048.0), "the row is sealed");
    assert!(states[1].validators.contains_key(&3), "member 3 reads as a validator");
    for viewer in [None, Some(2), Some(3)] {
        let r: Vec<(f64, f64)> = states.iter().map(|st| read(st, viewer)).collect();
        assert_eq!(r[0], (0.0, 0.0), "{viewer:?}");
        assert_eq!(r[1], (2048.0, 0.02), "{viewer:?}: the total is its bucket, and the ratio is that bucket's");
        assert_eq!(r[2], r[1], "{viewer:?}: a trade inside the bucket moves neither, whatever the exact use did");
        assert_eq!(r[3], (4096.0, 0.04), "{viewer:?}: both move at the bucket's edge, together");
    }

    // One level down, the same sum per seed member: the flow committed
    // through member 1, which carries these obligations alone. A covered
    // row holds its cover, so what the first purchase commits is its
    // covered part, 1,100.
    let held = edet_state::State::from_minor(c.covered_part());
    assert_eq!(held, 1_100.0, "the cover: {c:?}");
    let committed = |st: &edet_state::State, viewer: Option<u64>| {
        member(&NodeCore::new(0, st.clone()), 1, viewer)["seed"]["committed"]
            .as_f64()
            .unwrap()
    };
    // A stranger reads the bucket; the seed member itself and a
    // validator (every dev founder is one) read it exactly.
    assert_eq!((committed(&states[0], None), committed(&states[1], None)), (0.0, 2048.0));
    for viewer in [Some(1), Some(3)] {
        assert_eq!(committed(&states[1], viewer) - committed(&states[0], viewer), held, "{viewer:?} reads it exactly");
    }

    let open = book(0.0, &[1_100.0]);
    let ((b, _), (a, util)) = (read(&open[0], None), read(&open[1], None));
    assert_eq!(a - b, held, "an open chain serves the aggregate exactly");
    assert_eq!(util, open[1].utilisation());
}

/// **The sealed ratio reads 1.0 exactly when the ceiling binds, and never
/// before.** A bucket rounds up, so read off it alone a ceiling half drawn
/// reads full; below a binding ceiling the ratio stops at 0.99.
#[test]
fn a_sealed_ratio_reads_one_exactly_when_the_ceiling_binds() {
    let key = |i: u8| crate::block::pubkey_of(&crate::block::dev_secret(i));
    let drawn = |amount: f64| {
        let mut st = edet_state::State::default();
        // φ off: the fixture measures the sealed ratio, and its stakes are whole.
        st.params.stake_fraction = 1.0;
        st.add_seed_member(vec![key(0)], 100.0).expect("seed member");
        st.add_seed_member(vec![key(1)], 100.0).expect("seed member");
        st.params.seal_amounts = 1.0;
        let seller = st.new_account(vec![key(2)]);
        let buyer = st.new_account(vec![key(3)]);
        st.place_stake(0, buyer, 1_000.0);
        st.place_stake(1, buyer, 1_000.0);
        st.begin_block(60);
        apply(
            &mut st,
            edet_state::Tx::Sale {
                seller: Party::Member(seller),
                buyer: Party::Member(buyer),
                amount,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            [9u8; 32],
            30,
            &[key(2), key(3)],
            60,
        )
        .expect("a covered purchase");
        st
    };
    let ratio = |st: &edet_state::State| NetworkAggregates::compute(st).utilisation;
    let full = drawn(200.0);
    assert_eq!(full.utilisation(), 1.0, "the whole seed is drawn");
    assert_eq!(ratio(&full), 1.0, "and the ratio says so");
    let nearly = drawn(199.0);
    assert!(nearly.utilisation() < 1.0);
    assert_eq!(ratio(&nearly), 0.99, "its bucket reads more than the seed, and the ratio stops short of full");
}

/// **The covered total is what the seed stands behind, and a paid leg's hold
/// is not in it.** A seed member of 1,000 sells 600 on its own arc and holds
/// the cover; the buyer defaults and the seed member's balance pays its share
/// at once, so the piece's hold stays (the defaulter's standing consumed) and
/// is lifted from the seed. The covered total and the utilisation fall by the
/// lifted 600 and `committed_total` does not; new cover takes the lifted room,
/// 1,000 more, and the seed stands behind 1,000 of the 1,600 held: the ratio
/// reads 1.0 where the ceiling truly binds, the next purchase books uncovered,
/// and it never reads past the seed. On a sealed chain the bucket is of the
/// same figure.
///
/// Mutations that bite: serve `committed_total` as the covered total (600
/// after the default); read `State::utilisation` off the committed flow (0.6
/// after the default).
#[test]
fn the_covered_total_leaves_out_the_holds_a_paid_leg_lifted() {
    use edet_swarm::driver::Driver;
    let key = |i: u8| crate::block::pubkey_of(&crate::block::dev_secret(i));
    let mut st = edet_state::State::default();
    // The rule off (no carry, no levy) and φ one: the scene is the default.
    st.params.stake_fraction = 1.0;
    st.params.lapse = false;
    let founder = st.add_seed_member(vec![key(0)], 1_000.0).expect("seed member");
    let seller = st.new_account(vec![key(2)]);
    let (buyer, next, last) =
        (st.new_account(vec![key(3)]), st.new_account(vec![key(4)]), st.new_account(vec![key(5)]));
    st.place_stake(founder, buyer, 600.0);
    st.begin_block(60);
    let mut d = Driver::new(st);
    let sale = |seller: u64, buyer: u64, amount: f64| edet_state::Tx::Sale {
        seller: Party::Member(seller),
        buyer: Party::Member(buyer),
        amount,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let cfg = solo_cfg();
    let read = |st: &edet_state::State, seal: f64| {
        let mut st = st.clone();
        st.params.seal_amounts = seal;
        let v = network(&NodeCore::new(0, st.clone()), &cfg, None);
        (st.committed_total(), v["covered_credit"].as_f64().unwrap(), v["utilisation"].as_f64().unwrap())
    };

    d.ok(sale(founder, buyer, 600.0), &[key(0), key(3)]);
    assert_eq!(read(&d.st, 0.0), (600.0, 600.0, 0.6), "covered whole on the founder's arc");
    d.goto(31);
    let leg = d.st.members[&founder].legs.first().copied().expect("the founder's pair");
    assert_eq!(d.st.contracts[&leg.0].status, ContractStatus::Settled, "its balance paid the share at once");
    assert_eq!(d.st.contracts[&leg.1].status, ContractStatus::Expired, "and the piece holds, in default");
    assert_eq!(read(&d.st, 0.0), (600.0, 0.0, 0.0), "the hold stays, and the seed stands behind none of it");
    assert_eq!(read(&d.st, 1.0), (600.0, 0.0, 0.0), "sealed, the bucket of what it stands behind");

    // Staked now, so no day of decay stands between the stakes and the reading.
    d.st.place_stake(founder, next, 1_000.0);
    d.st.place_stake(founder, last, 100.0);
    d.ok(sale(seller, next, 1_000.0), &[key(2), key(4)]);
    assert!(
        d.st.contracts
            .values()
            .any(|c| c.debtor == next && c.covered && c.uncovered == 0),
        "covered whole"
    );
    assert_eq!(read(&d.st, 0.0), (1_600.0, 1_000.0, 1.0), "the seed is drawn to its declaration, and no further");
    assert_eq!(read(&d.st, 1.0), (1_600.0, 1_024.0, 1.0), "and the sealed ratio says the ceiling binds");
    d.ok(sale(seller, last, 10.0), &[key(2), key(5)]);
    let late = d.st.contracts.values().find(|c| c.debtor == last).expect("the last purchase");
    assert!(!late.covered, "which it does: the next purchase books uncovered");
}

/// The solo node's configuration a view reads, with nothing behind it.
fn solo_cfg() -> Config {
    Config {
        index: 0,
        listen_port: 0,
        peers: vec![],
        allow_unsigned: false,
        data_dir: None,
        snapshot_interval: 0,
        prune_margin_blocks: crate::replica::DEFAULT_PRUNE_MARGIN_BLOCKS,
        bind_all: false,
        cors_ports: vec![],
        trust_forwarded_for: false,
        ipv6_source_prefix: crate::serve::DEFAULT_IPV6_SOURCE_PREFIX,
        ipv6_coarse_factor: crate::serve::COARSE_SOURCE_FACTOR,
        dry_run_permits: crate::serve::default_dry_run_permits(),
        recovered_from: None,
    }
}

/// **The seat rows are counted in the SEAT unit**: a row holds one seat
/// unit of flow (`ParamKey::SeatFraction`), a dial apart from the bond
/// unit, so `/head`'s ceiling is the seed over the seat unit and the room
/// what the seats hold takes off it in the same unit; and the member's
/// own detail serves the seat unit beside the bond unit, which is what
/// `seat_reach` is divided by.
///
/// Mutation that bites: divide either figure by the bond unit; with the
/// seat unit at four times the bond's, the ceiling reads 250 against 62.
#[test]
fn the_seat_rows_are_counted_in_the_seat_unit() {
    use edet_swarm::driver::Driver;
    use edet_swarm::keys::{fresh_key, member_key};

    let mut st = edet_state::State::default();
    let founder = st
        .add_seed_member(vec![member_key(0)], 2_500.0)
        .expect("a founding seed member");
    st.params.seat_fraction = 4.0 * st.params.bond_fraction;
    let mut d = Driver::new(st);
    for n in 0..2 {
        let k = fresh_key(7, n);
        d.apply(
            edet_state::Tx::Sale {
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
    let (seat, bond) = (d.st.params.seat_unit(), d.st.params.bond_unit());
    assert_ne!(seat, bond, "the dials must differ, or the probe proves nothing");

    let core = NodeCore::new(0, d.st);
    let h = head(&core, None);
    assert_eq!(h["seat_committed"].as_f64(), Some(2.0 * seat), "two rows hold two seat units: {h}");
    let ceiling = (2_500.0 / seat) as u64;
    assert_eq!(h["seat_ceiling_rows"].as_u64(), Some(ceiling), "{h}");
    assert_eq!(h["seat_room_rows"].as_u64(), Some(ceiling - 2), "{h}");

    let bond_view = &member(&core, founder, Some(founder))["operation_bond"];
    assert_eq!(bond_view["unit"].as_f64(), Some(bond), "`unit` stays the bond unit: {bond_view}");
    assert_eq!(bond_view["seat_unit"].as_f64(), Some(seat), "{bond_view}");
}

/// **`/network` serves the live roll beside the external seed, and the
/// reserve, both sealed like the rows they sum**: on a sealed chain their
/// buckets, to every caller, a validator included (the live roll never
/// above the external seed); on an open chain the exact figures. The
/// reserve moves by each receipt on a lent leg, by what is paid to a member
/// that has left and by the balance a suspended member's exit gives up, so
/// an exact reserve differenced across a block reads that amount.
///
/// Mutation that bites: serve either from its exact figure; the sealed
/// read gives 60,000 where the seal says 65,536, or 5.5 where it says 8.
#[test]
fn the_network_serves_the_live_roll_and_the_reserve_sealed() {
    let (core, _c) = visibility_fixture();
    let cfg = solo_cfg();
    let mut st = core.replica.state.clone();
    insert_leg(&mut st, 0, 25_000.0, 25_000.0);
    insert_leg(&mut st, 1, 15_000.0, 15_000.0);
    past_the_grace(&mut st, 1);
    st.recovered = edet_state::State::to_minor(5.5);
    assert_eq!(edet_state::State::from_minor(st.live_external_minor()), 60_000.0, "the fixture's live roll");
    for viewer in [None, Some(0), Some(2), Some(3)] {
        let v = network(&NodeCore::new(0, st.clone()), &cfg, viewer);
        assert_eq!(v["external_seed"].as_f64(), Some(100_000.0), "{viewer:?}: {v}");
        assert_eq!(v["live_external_seed"].as_f64(), Some(65_536.0), "{viewer:?}: the live roll is its bucket");
        assert_eq!(v["reserve"].as_f64(), Some(8.0), "{viewer:?}: the reserve is its bucket");
    }
    let mut open = st.clone();
    open.params.seal_amounts = 0.0;
    let v = network(&NodeCore::new(0, open), &cfg, None);
    assert_eq!(v["live_external_seed"].as_f64(), Some(60_000.0), "an open chain serves it exactly: {v}");
    assert_eq!(v["reserve"].as_f64(), Some(5.5), "{v}");

    // With no levy debt past the grace the live roll is the external
    // seed, whose bucket is not served above it.
    let v = network(&core, &cfg, Some(2));
    assert_eq!(v["live_external_seed"].as_f64(), Some(100_000.0), "{v}");
    assert_eq!(v["reserve"].as_f64(), Some(0.0), "{v}");
}

/// **The count of unlisted peers at the consensus port reaches a
/// validator and nobody else**: it says the operator's firewall leaks,
/// which is the operator's to fix. An anonymous caller, a party and a
/// bystander are served no `unlisted_peers`; a validator is served the
/// engine's count as the read found it.
///
/// Mutation that bites: serve it outside the validator branch; the
/// anonymous read carries the count.
#[test]
fn the_unlisted_peer_count_reaches_a_validator_alone() {
    let (core, _c) = visibility_fixture();
    let cfg = solo_cfg();
    let mut base = core.read_base();
    base.unlisted_peers = 3;
    for viewer in [None, Some(0), Some(2)] {
        let v = network_on(&base, &cfg, viewer);
        assert!(v.get("unlisted_peers").is_none(), "{viewer:?} is served the count: {v}");
    }
    let v = network_on(&base, &cfg, Some(3));
    assert_eq!(v["unlisted_peers"].as_u64(), Some(3), "a validator is served it: {v}");
    assert!(network(&core, &cfg, Some(3))["unlisted_peers"].is_u64(), "the in-process read serves it too");
}
