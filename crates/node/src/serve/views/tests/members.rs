//! Tests of the member and contract views: what each viewer is shown of an amount, a
//! counterparty, a reputation and a lookup.

use serde_json::Value;

use edet_state::apply;
use edet_state::types::{MemberStatus, Party};
use edet_view::disclose::{contract_view, member_address};

use crate::serve::core::NodeCore;
use crate::serve::dev_genesis;
use crate::serve::views::members::{contracts, member, whois};
use crate::serve::views::Page;

use super::{insert_leg, members, past_the_grace, visibility_fixture};

/// Genesis + one Sale contract of 30 (within a fresh founder's
/// starting capacity — see `three_node_cluster_commits_and_agrees` in
/// `serve::tests` for the same amount), at the given `seal_amounts`
/// setting.
fn contract_after_accept(seal_amounts: f64) -> (edet_state::State, edet_state::types::Contract) {
    let mut st = dev_genesis(5);
    st.params.seal_amounts = seal_amounts;
    st.begin_block(60);
    let debtor_key = st.members[&0].keys[0];
    let creditor_key = st.members[&1].keys[0];
    apply(
        &mut st,
        edet_state::Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 30.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        [1u8; 32],
        30,
        &[debtor_key, creditor_key],
        60,
    )
    .expect("accept should succeed");
    let c = st.contracts.values().next().map(|c| (**c).clone()).expect("contract created");
    (st, c)
}

#[test]
fn sealed_view_buckets_amounts_and_unsealed_view_reports_them_exactly() {
    let (st_sealed, c_sealed) = contract_after_accept(1.0);
    // No viewer threaded (`None`): the no-viewer path must keep today's
    // sealed-for-everyone behavior (§Stability step 4) — the whole point of
    // this pre-existing test staying green unmodified.
    let sealed = contract_view(&c_sealed, &st_sealed, None);
    assert_eq!(sealed["outstanding"].as_f64(), Some(32.0), "30 must round up to the next power of two");
    assert_eq!(sealed["original"].as_f64(), Some(32.0));

    let (st_open, c_open) = contract_after_accept(0.0);
    let open = contract_view(&c_open, &st_open, None);
    assert_eq!(open["outstanding"].as_f64(), Some(30.0), "unsealed view must report the exact amount");
    assert_eq!(open["original"].as_f64(), Some(30.0));
}

#[test]
fn sealing_threshold_is_the_documented_half() {
    // Below 0.5: still open. At/above: sealed. (Matches `seal_amount`'s
    // `>= 0.5` check, so a governed value mid-transition reads
    // predictably.)
    let (below, c_below) = contract_after_accept(0.49);
    assert_eq!(contract_view(&c_below, &below, None)["outstanding"].as_f64(), Some(30.0));
    let (at, c_at) = contract_after_accept(0.5);
    assert_eq!(contract_view(&c_at, &at, None)["outstanding"].as_f64(), Some(32.0));
}

#[test]
fn anonymous_read_sees_a_bucketed_amount_and_no_counterparty_identity() {
    let (core, _c) = visibility_fixture();
    let v = contracts(&core, None, Page::first());
    let entry = &v.as_array().unwrap()[0];
    assert_eq!(entry["outstanding"].as_f64(), Some(32.0), "anonymous read must bucket the amount");
    assert!(entry.get("debtor").is_none(), "anonymous read must not learn the debtor's identity");
    assert!(entry.get("creditor").is_none(), "anonymous read must not learn the creditor's identity");
}

#[test]
fn a_party_sees_the_exact_amount_and_identity() {
    let (core, _c) = visibility_fixture();
    let v = contracts(&core, Some(0), Page::first()); // the debtor themself
    let entry = &v.as_array().unwrap()[0];
    assert_eq!(entry["outstanding"].as_f64(), Some(30.0), "a party must see the exact amount");
    assert_eq!(entry["debtor"].as_u64(), Some(0));
    assert_eq!(entry["creditor"].as_u64(), Some(1));
}

#[test]
fn a_non_party_authenticated_member_sees_a_bucketed_amount_and_no_counterparty() {
    let (core, _c) = visibility_fixture();
    let v = contracts(&core, Some(2), Page::first()); // bystander: authenticated, not a party, not a validator
    let entry = &v.as_array().unwrap()[0];
    assert_eq!(entry["outstanding"].as_f64(), Some(32.0), "a non-party member still gets the bucket");
    assert!(entry.get("debtor").is_none(), "a non-party member must not learn the debtor's identity");
    assert!(entry.get("creditor").is_none(), "a non-party member must not learn the creditor's identity");
}

#[test]
fn a_validator_sees_exact_everything() {
    let (core, _c) = visibility_fixture();
    let v = contracts(&core, Some(3), Page::first()); // validator, uninvolved in the contract
    let entry = &v.as_array().unwrap()[0];
    assert_eq!(entry["outstanding"].as_f64(), Some(30.0), "a validator sees the exact amount");
    assert_eq!(entry["debtor"].as_u64(), Some(0));
    assert_eq!(entry["creditor"].as_u64(), Some(1));
}

#[test]
fn reputation_fields_are_hidden_from_an_anonymous_caller_but_visible_to_any_member() {
    let (core, _c) = visibility_fixture();
    let anon = members(&core, None, Page::first());
    let m0_anon = anon.as_array().unwrap().iter().find(|m| m["id"] == 0).unwrap();
    assert!(m0_anon.get("open_default").is_none(), "anonymous callers see no reputation signal at all");
    assert!(m0_anon.get("d_in").is_none());

    // the default: ANY authenticated member (not just a party) prices a
    // stranger's risk — member 2 is a bystander, not a party to anything
    // involving member 0.
    let auth = members(&core, Some(2), Page::first());
    let m0_auth = auth.as_array().unwrap().iter().find(|m| m["id"] == 0).unwrap();
    assert!(m0_auth.get("open_default").is_some(), "an authenticated member sees reputation signals");
}

/// **Who backs whom is not served to an anonymous caller.** A pair's
/// first trade writes a stake from payer to payee, so a list served to
/// anybody would date every first contact for a watcher with no account.
/// Member 0 has paid member 1 (a stake 0 -> 1): member 1's backers name
/// member 0 to any member's signed read, and an anonymous read carries no
/// `backers` at all (absent: not known for this read, never "nobody").
///
/// Mutation that bites: insert `backers` whatever the viewer.
#[test]
fn the_backer_list_is_served_to_a_member_and_not_to_an_anonymous_caller() {
    let (core, _c) = visibility_fixture();
    let mut st = core.replica.state.clone();
    st.edges.insert((0, 1), 500);
    let core = NodeCore::new(0, st);
    let anonymous = member(&core, 1, None);
    assert!(anonymous.get("backers").is_none(), "{anonymous}");
    let bystander = member(&core, 1, Some(2));
    let backers = bystander["backers"].as_array().expect("a member reads the list");
    assert_eq!(backers.len(), 1, "{bystander}");
    assert_eq!(backers[0]["member"], 0);
    assert!(backers[0]["amount"].as_f64().is_some_and(|a| a > 0.0));
    let validator = member(&core, 1, Some(3));
    assert!(validator.get("backers").is_some());
}

#[test]
fn member_view_drops_relationship_fields_for_a_non_qualifying_viewer() {
    let (core, _c) = visibility_fixture();
    let non_party = member(&core, 0, Some(2));
    assert!(
        non_party.get("guardian").is_none(),
        "the relationship family must be absent, not zeroed, for a non-qualifying viewer"
    );
    assert!(non_party.get("operation_bond").is_none());
    assert!(non_party.get("beneficiaries").is_none());
    assert!(non_party.get("pool").is_none());
    // But `backers` and `capacity` are served to ANY authenticated member,
    // a non-party included, and deliberately so: the whole model rests on
    // standing being legible to the members, and a stake is a creditor's
    // recorded placement rather than a private fact. The amounts inside
    // still follow the visibility rule every amount does.
    assert!(non_party.get("backers").is_some(), "who backs an account is a member's to read; how much is not");
    assert!(non_party.get("capacity").is_some());

    let self_view = member(&core, 0, Some(0));
    assert!(self_view.get("guardian").is_some(), "the member themself sees their own relationship fields");
    assert!(self_view.get("operation_bond").is_some());

    let validator_view = member(&core, 0, Some(3));
    assert!(validator_view.get("guardian").is_some(), "a validator sees relationship fields too");
}

/// CHANGED DELIBERATELY: this test previously asserted that an
/// authenticated non-validator member scanning someone else's address was
/// REFUSED. That assertion encoded a misreading of the endpoint table's
/// `whois` row, which permits "the viewer to already hold the address/pubkey
/// they're asking about" as its first clause, and it made the product
/// unusable — a member who is not a validator could not resolve a seller,
/// so could not buy from anyone (see `whois`'s doc comment; `just e2e`
/// proves it against a running node with a real admitted member, and
/// fails on exactly this step if the old rule comes back).
///
/// What must NOT change is the anonymous case: that is the
/// scan-and-resolve primitive §Model actually flags, and it stays refused.
#[test]
fn whois_refuses_an_anonymous_scan_but_allows_any_authenticated_member() {
    let mut st = edet_state::State::default();
    st.add_seed_member(vec![[31u8; 32]], 25_000.0).expect("member 0");
    st.add_seed_member(vec![[32u8; 32]], 25_000.0).expect("member 1 (bystander)");
    st.add_seed_member(vec![[33u8; 32]], 25_000.0).expect("member 2 (validator)");
    st.set_consensus_key(2, [0xC2u8; 32]).expect("consensus key");
    st.set_genesis_validator(2, 1).expect("member 2 is a validator");
    let addr0 = member_address(&st.members[&0]).expect("an address");
    let core = NodeCore::new(0, st);

    // An anonymous lookup of an address: refused, and the caller walks the
    // public list for it instead, a page per 500 members at the price of
    // eight reads (`whois`'s note on what the gate buys).
    let r = whois(&core, &addr0, None);
    assert_eq!(r["member"], Value::Null);
    assert!(r.get("error").is_some(), "an anonymous resolve is refused");

    // An authenticated bystander resolving an address they were handed:
    // ALLOWED. This is the buyer-with-a-QR-code case, and it is the whole
    // reason addresses are published in the first place. The endpoint table
    // makes `id`/`address`/`status` visible to everyone anyway, so this reveals
    // nothing the members list does not — the financial and relationship
    // families it must not compose with stay behind `full_access`.
    let r = whois(&core, &addr0, Some(1));
    assert_eq!(r["member"].as_u64(), Some(0), "a member must be able to resolve a counterparty");
    assert!(r.get("error").is_none());

    // The member resolving their own address: allowed.
    let r = whois(&core, &addr0, Some(0));
    assert_eq!(r["member"].as_u64(), Some(0));
    assert!(r.get("error").is_none());

    // A validator resolving someone else's address: allowed.
    let r = whois(&core, &addr0, Some(2));
    assert_eq!(r["member"].as_u64(), Some(0));
    assert!(r.get("error").is_none());

    // A needle that matches no one reads as "not yet" for ANY viewer,
    // anonymous included. This is what lets a newly created identity poll
    // for its own admission before it is a member — see `whois`'s own note
    // on why the resulting member/non-member distinction is accepted.
    let miss = whois(&core, "0xdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef", None);
    assert_eq!(miss["member"], Value::Null);
    assert!(miss.get("error").is_none(), "the admission poll must read as 'not yet', never as an error");
}

/// **An anonymous `/whois` of a KEY answers the same for every key.** The
/// list withholds keys from an anonymous caller, so the lookup must not
/// say which keys name a row: a seated key and a key nobody holds are both
/// answered `{"member": null, "address": <the key's address here>}`, a
/// function of the needle and the chain id alone. A member's signed lookup
/// still names the row.
///
/// Mutation that bites: resolve the key before asking whether the caller
/// is anonymous (the seated key reads as a refusal again).
#[test]
fn an_anonymous_key_lookup_reads_the_same_for_every_key() {
    let mut st = edet_state::State { chain_id: "edet-whois".to_string(), ..Default::default() };
    st.add_seed_member(vec![[31u8; 32]], 25_000.0).expect("member 0");
    let core = NodeCore::new(0, st);
    let seated = crate::block::hex32(&[31u8; 32]);
    let fresh = crate::block::hex32(&[47u8; 32]);
    let shape = |v: &Value| {
        let mut keys: Vec<String> = v.as_object().expect("an object").keys().cloned().collect();
        keys.sort();
        keys
    };
    let (a, b) = (whois(&core, &seated, None), whois(&core, &fresh, None));
    assert_eq!(shape(&a), shape(&b), "{a} / {b}");
    assert_eq!(a["member"], Value::Null, "{a}");
    let derived =
        |k: [u8; 32]| edet_view::disclose::address_hex(&edet_view::disclose::key_address_bytes("edet-whois", &k));
    assert_eq!(a["address"], derived([31u8; 32]));
    assert_eq!(b["address"], derived([47u8; 32]));
    // The signed path is unchanged: a member resolves the key to its row.
    assert_eq!(whois(&core, &seated, Some(0))["member"].as_u64(), Some(0));
    // An anonymous ADDRESS lookup keeps its refusal (`/members` serves that
    // mapping anyway; the price is the page).
    let addr0 = member_address(&core.replica.state.members[&0]).expect("an address");
    assert!(whois(&core, &addr0, None).get("error").is_some());
}

/// **A member's own view must report the allowance the gate will grant**,
/// not the allowance minus what they have spent.
///
/// `free_remaining` was `bond_free_allowance - bond_free_used`, with no test
/// that the member qualifies for an allowance at all — and the gate grants
/// none to a member with nothing to lose, because a per-key allowance is the
/// free-signature bound's own defect one layer down. So a member whose
/// backing had been withdrawn read **32 of 32 free actions** in their own
/// wallet, in the "good" tone, while every write came back `ET-BND-001`.
/// That is the allowance cliff, and the client could not warn about it
/// because the figure it was given said there was nothing to warn about.
#[test]
fn the_allowance_a_member_reads_is_the_allowance_the_gate_grants() {
    let mut core = NodeCore::new(0, dev_genesis(2));
    let st = &mut core.replica.state;
    let m = st.new_account(vec![[9u8; 32]]);

    // Nobody has backed them, so the gate grants nothing and the view must
    // agree — this is also every newcomer's first moment.
    let before = member(&core, m, Some(m));
    assert_eq!(before["operation_bond"]["free_remaining"].as_u64(), Some(0));
    assert_eq!(before["operation_bond"]["established"].as_bool(), Some(false));
    assert_eq!(edet_state::bond::free_remaining(&core.replica.state, m), 0);

    // Backed the only way anything is backed here: they owe, and they pay.
    let key0 = core.replica.state.members[&0].keys[0];
    let mine = [9u8; 32];
    edet_state::apply(
        &mut core.replica.state,
        edet_state::Tx::Sale {
            seller: edet_state::types::Party::Member(0),
            buyer: edet_state::types::Party::Member(m),
            amount: 100.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        [21u8; 32],
        30,
        &[key0, mine],
        0,
    )
    .expect("a first trade is uncovered, not refused");
    edet_state::apply(
        &mut core.replica.state,
        edet_state::Tx::repayment(m, 0, 100.0),
        [22u8; 32],
        30,
        &[key0, mine],
        0,
    )
    .expect("and repaying it is what confers the standing");
    assert!(core.replica.state.conferrable(m) > 0.0, "the fixture must actually have backed them");
    // Written behind the node's copy, as no block writes: say so.
    core.moved();

    let after = member(&core, m, Some(m));
    assert_eq!(
        after["operation_bond"]["free_remaining"].as_u64(),
        Some(u64::from(core.replica.state.params.bond_free_allowance)),
        "the view and the gate answer with one function"
    );
    assert_eq!(
        after["operation_bond"]["established"].as_bool(),
        Some(edet_state::bond::established(&core.replica.state, m)),
        "and the qualification underneath it is served rather than re-derived"
    );
}

/// **A support listing serves the shares it names, on both sides.** A
/// share needs no approval — it pays the beneficiary's debts, which is
/// never a loss to them — so the supporter's view names the share and the
/// beneficiary's names the same share from the other side.
#[test]
fn a_support_listing_serves_its_share_on_both_sides() {
    let mut core = NodeCore::new(0, dev_genesis(2));
    let key0 = core.replica.state.members[&0].keys[0];
    edet_state::apply(
        &mut core.replica.state,
        edet_state::Tx::ListBeneficiaries { supporter: 0, entries: vec![(1, 0.25)] },
        [30u8; 32],
        30,
        &[key0],
        0,
    )
    .expect("a supporter lists a beneficiary");
    let listed = member(&core, 0, Some(0));
    let ben = &listed["beneficiaries"][0];
    assert_eq!(ben["member"].as_u64(), Some(1));
    assert_eq!(ben["share"].as_f64(), Some(0.25));
    let theirs = member(&core, 1, Some(1));
    assert_eq!(theirs["supporters"][0]["member"].as_u64(), Some(0));
    assert_eq!(theirs["supporters"][0]["share"].as_f64(), Some(0.25));
    // An anonymous caller reads neither.
    assert!(member(&core, 0, None).get("beneficiaries").is_none());
}

/// The visibility fixture with a leg of member 0's of 21,000, of which the
/// levy lent 20,000, standing past the grace (`LEVY_FRANCHISE_TERMS` terms
/// after its date and a day).
fn lent_leg_fixture() -> (NodeCore, u64) {
    let (core, _c) = visibility_fixture();
    let mut st = core.replica.state.clone();
    let leg = insert_leg(&mut st, 0, 21_000.0, 20_000.0);
    past_the_grace(&mut st, 1);
    (NodeCore::new(0, st), leg)
}

/// **What the levy lent of a leg is an amount on the row, sealed like its
/// outstanding**: exact to the seed member and a validator, bucketed for
/// a bystander and an anonymous reader. The leg's two parts are the lent
/// part (owed back to the holders) and the rest (still owed to the
/// community), so served exact to a bystander it would read the very
/// split the parts' buckets withhold.
///
/// Mutation that bites: serve `from_minor(c.lent)` unsealed; the
/// bystander reads 20,000 where the seal says 32,768.
#[test]
fn a_leg_serves_what_the_levy_lent_sealed_like_its_outstanding() {
    let (core, leg) = lent_leg_fixture();
    let row = |viewer: Option<u64>| {
        let v = contracts(&core, viewer, Page::first());
        v.as_array()
            .expect("rows")
            .iter()
            .find(|r| r["id"].as_u64() == Some(leg))
            .cloned()
            .expect("the leg")
    };
    for viewer in [Some(0u64), Some(3)] {
        let v = row(viewer);
        assert_eq!(v["lent"].as_f64(), Some(20_000.0), "exact for {viewer:?}: {v}");
        assert_eq!(v["creditor_part"].as_f64(), Some(20_000.0), "the lent part is owed back: {v}");
        assert_eq!(v["community_part"].as_f64(), Some(1_000.0), "the rest is the community's: {v}");
        assert_eq!(v["owed"].as_str(), Some("community"), "a leg partly lent is still owed to the community: {v}");
    }
    for viewer in [None, Some(2)] {
        let v = row(viewer);
        assert_eq!(v["lent"].as_f64(), Some(32_768.0), "sealed for {viewer:?}: {v}");
    }
    let mut open = core.replica.state.clone();
    open.params.seal_amounts = 0.0;
    let c = open.contracts[&leg].clone();
    assert_eq!(contract_view(&c, &open, None)["lent"].as_f64(), Some(20_000.0), "an open chain serves it exactly");
}

/// **A seed member's detail serves the seed it votes with beside its
/// declaration**, disclosed as `committed` is: exact to the member and a
/// validator, bucketed for a bystander, and never above the declaration,
/// which is public. Inside the grace the two are one figure.
///
/// Mutation that bites: serve `live_seed_minor` unsealed; the bystander
/// reads 5,000 where the seal says 8,192.
#[test]
fn a_seed_members_live_seed_is_served_beside_its_declaration_sealed_like_committed() {
    let (core, _leg) = lent_leg_fixture();
    for viewer in [Some(0u64), Some(3)] {
        let seed = &member(&core, 0, viewer)["seed"];
        assert_eq!(seed["declared"].as_f64(), Some(25_000.0), "{viewer:?}: {seed}");
        assert_eq!(seed["live"].as_f64(), Some(5_000.0), "exact for {viewer:?}: {seed}");
    }
    let seed = &member(&core, 0, Some(2))["seed"];
    assert_eq!(seed["live"].as_f64(), Some(8_192.0), "sealed for a bystander: {seed}");
    assert_eq!(seed["declared"].as_f64(), Some(25_000.0), "the declaration is public: {seed}");

    // A seed member owing nothing votes whole, and its bucket is not
    // served above the declaration it cannot exceed.
    let seed = &member(&core, 1, Some(2))["seed"];
    assert_eq!(seed["live"].as_f64(), Some(25_000.0), "{seed}");

    // Inside the grace the leg takes nothing from the vote.
    let mut st = core.replica.state.clone();
    past_the_grace(&mut st, 0);
    let seed = &member(&NodeCore::new(0, st), 0, Some(0))["seed"];
    assert_eq!(seed["live"].as_f64(), Some(25_000.0), "inside the grace: {seed}");
}

/// **A member's detail serves what it sold in the last term and this one,
/// sealed like its balance**: exact to the member and a validator, the
/// bucket to a bystander and an anonymous reader. The last term's figure
/// is null until the chain has run a term whole, so a community's first
/// terms show none.
///
/// Mutations that bite: serve the tally unsealed in `disclose::member_view`;
/// the bystander reads 30.00 where the seal says 32. Serve the last term's
/// figure whatever `State::last_term_ran` says; the fixture's first term
/// serves 0 where it serves no figure.
#[test]
fn a_members_sales_are_served_sealed_like_its_balance() {
    let (core, _c) = visibility_fixture();
    for viewer in [Some(1u64), Some(3)] {
        let sold = &member(&core, 1, viewer)["sold"];
        assert_eq!(sold["this_term"].as_f64(), Some(30.0), "exact for {viewer:?}: {sold}");
        assert!(sold["last_term"].is_null(), "no term has run whole: {sold}");
    }
    for viewer in [Some(2u64), None] {
        let sold = &member(&core, 1, viewer)["sold"];
        assert_eq!(sold["this_term"].as_f64(), Some(32.0), "sealed for {viewer:?}: {sold}");
    }
    assert_eq!(member(&core, 0, Some(0))["sold"]["this_term"].as_f64(), Some(0.0), "the buyer sold nothing");

    // Two terms on from a chain that started on its first day, with the
    // sale counted in the term before this one.
    let mut st = core.replica.state.clone();
    let term = st.params.min_maturity_epochs;
    st.started_epoch = 1;
    st.epoch = 2 * term;
    // The replay record windows the old epoch; a jump leaves nothing in it.
    st.applied_by_expiry = Default::default();
    st.members.get_mut(&1).expect("the seller").sold = edet_state::types::Sold { term: 1, this: 3_000, before: 0 };
    let core = NodeCore::new(0, st);
    let sold = &member(&core, 1, Some(1))["sold"];
    assert_eq!((sold["last_term"].as_f64(), sold["this_term"].as_f64()), (Some(30.0), Some(0.0)), "{sold}");
    assert_eq!(member(&core, 1, Some(2))["sold"]["last_term"].as_f64(), Some(32.0), "sealed alike");
}

/// **A member's own detail says whether a proposal of its clears the
/// floor** (`may_propose`, `bond::has_something_to_lose`), beside
/// `established`, which also asks the status: a suspended seed member
/// may propose (its reinstatement) and is not established, a key with
/// nothing may do neither. Behind the member's own access, with the rest
/// of `operation_bond`.
///
/// Mutation that bites: serve `established` as `may_propose`; the
/// suspended seed member reads false.
#[test]
fn a_member_is_told_whether_it_may_propose_beside_whether_it_is_established() {
    let (core, _c) = visibility_fixture();
    let bond = |core: &NodeCore, id: u64, viewer: Option<u64>| member(core, id, viewer)["operation_bond"].clone();
    let b = bond(&core, 0, Some(0));
    assert_eq!(b["may_propose"].as_bool(), Some(true), "{b}");
    assert_eq!(b["established"].as_bool(), Some(true), "{b}");
    assert!(bond(&core, 0, Some(2)).is_null(), "a bystander is served no operation bond");

    let mut st = core.replica.state.clone();
    st.members.get_mut(&0).expect("member 0").status = MemberStatus::Suspended;
    let fresh = st.new_account(vec![[0x5Au8; 32]]);
    let core = NodeCore::new(0, st);
    let b = bond(&core, 0, Some(0));
    assert_eq!(b["may_propose"].as_bool(), Some(true), "a suspended seed member may propose: {b}");
    assert_eq!(b["established"].as_bool(), Some(false), "and is not established: {b}");
    let b = bond(&core, fresh, Some(fresh));
    assert_eq!(b["may_propose"].as_bool(), Some(false), "a key with nothing may not: {b}");
    assert_eq!(b["established"].as_bool(), Some(false), "{b}");
}

/// **A seed member is told the last epoch it votes in unless it signs**
/// (`seed.vote_lapses_at`, `State::vote_lapses_at`): its last applied
/// signature plus twelve of the chain's terms, served to the member and to
/// a validator beside `seed.live`. A bystander and an anonymous read are
/// served no date, since when a member last signed is its own activity;
/// they still read the declaration and the sealed live figure.
///
/// Mutation that bites: insert `vote_lapses_at` outside the `full_access`
/// branch in `disclose::member_view`; the bystander reads the date.
#[test]
fn a_seed_member_is_told_when_its_vote_lapses_and_a_bystander_is_not() {
    let (core, _c) = visibility_fixture();
    let mut st = core.replica.state.clone();
    // The fixture's rows were seated and signed at genesis, epoch 0, which
    // reads as signing now; the block that opens the chain's first day
    // stamps them there, and the chain then runs a block a day (a block
    // days after the last would be a halt, which pauses the clock).
    for epoch in 1..=150 {
        st.begin_block(st.epoch_start(epoch));
    }
    assert_eq!(st.epoch, 150);
    let window = edet_kernel::constants::FRANCHISE_SILENCE_TERMS * st.params.min_maturity_epochs;
    let core = NodeCore::new(0, st);
    let seed = |viewer: Option<u64>| member(&core, 0, viewer)["seed"].clone();
    assert_eq!(seed(Some(0))["vote_lapses_at"].as_u64(), Some(1 + window), "the member reads its date");
    assert_eq!(seed(Some(3))["vote_lapses_at"].as_u64(), Some(1 + window), "and so does a validator");
    assert!(seed(Some(2)).get("vote_lapses_at").is_none(), "a bystander is served no date");
    assert!(seed(None).get("vote_lapses_at").is_none(), "nor is an anonymous read");
    assert!(seed(Some(2))["declared"].as_f64().is_some(), "though both read the declaration");
    assert!(seed(Some(2))["live"].as_f64().is_some(), "and the live figure, sealed");
}
