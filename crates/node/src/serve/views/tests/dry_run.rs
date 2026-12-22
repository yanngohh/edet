//! Tests of the dry run of a transaction and of a submitted transaction's outcome.

use serde_json::{json, Value};

use edet_state::apply;
use edet_state::types::{Owed, ParamKey, Party};

use crate::serve::core::NodeCore;
use crate::serve::dev_genesis;
use crate::serve::pending::{Ed25519, PendingSignReq};
use crate::serve::views::dry_run::{check_tx, outcome_is_told_to};

// --- operation-bond disclosure -----------------------------------------

/// Wrap a bare `Tx` in the envelope shape `check_tx` takes, signed by
/// nobody: the dry run counts the CALLER's own claimed key without a
/// signature, so a draft a member claims alone is exercised without
/// signing anything.
fn unsigned(tx: edet_state::Tx, signers: Vec<edet_state::types::Key>) -> crate::block::SignedTx {
    crate::block::SignedTx { tx, nonce: [7u8; 16], not_after_epoch: 30, signers, signatures: vec![] }
}

#[test]
fn check_tx_quotes_the_bond_from_the_same_schedule_the_gate_enforces() {
    let mut core = NodeCore::new(0, dev_genesis(5));
    let unit = core.replica.state.params.bond_unit();
    let key0 = core.replica.state.members[&0].keys[0];
    let key1 = core.replica.state.members[&1].keys[0];

    // A state-growing class quotes multiple x unit, and the wallet is
    // told when the reservation comes back.
    let propose = || edet_state::Tx::Propose {
        author: 0,
        kind: edet_state::types::ProposalKind::ParamChange { key: ParamKey::RiskK, value: 0.6 },
    };
    let v = check_tx(&core, &unsigned(propose(), vec![key0]), 60, Some(0));
    assert_eq!(
        v["bond"]["amount"].as_f64(),
        Some(edet_state::bond::bond_multiple(&core.replica.state, &propose()) * unit),
        "the quote must be the schedule's own multiple, not a second copy of the table"
    );
    assert_eq!(v["bond"]["release_epochs"].as_u64(), Some(core.replica.state.params.bond_release_epochs));

    // The recovery classes are free, and a wallet must be able to say so
    // BEFORE the member is cornered — that is the whole reason a
    // defaulted member can still repay its way out. Which sale is a
    // repayment is read off the book, so the quote needs a debt behind it.
    edet_state::apply(
        &mut core.replica.state,
        edet_state::Tx::Sale {
            seller: edet_state::types::Party::Member(1),
            buyer: edet_state::types::Party::Member(0),
            amount: 40.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        [41u8; 32],
        30,
        &[key0, key1],
        0,
    )
    .expect("a debt to repay");
    let quote = |core: &mut NodeCore, amount: f64| {
        check_tx(core, &unsigned(edet_state::Tx::repayment(0, 1, amount), vec![key0]), 60, Some(0))["bond"]["amount"]
            .as_f64()
    };
    assert_eq!(quote(&mut core, 40.0), Some(0.0), "a sale that nets entirely is a repayment and quotes free");
    assert_eq!(quote(&mut core, 40.02), Some(unit), "one for more than is owed is an ordinary sale, bonded");

    // To a stranger the same draft is quoted what a purchase pays: whether
    // it is free turns on the parties' books, which a bisected amount
    // would read back on a sealed chain.
    //
    // Mutation that bites: quote `bond_multiple` to every caller.
    let stranger = check_tx(&core, &unsigned(edet_state::Tx::repayment(0, 1, 40.0), vec![key0]), 60, None);
    assert_eq!(stranger["bond"]["amount"].as_f64(), Some(unit), "a stranger is not told the sale is free");
}

/// **A seating trade is never covered by the allowance, and the quote must
/// say so.** The wallet reads `free_remaining` to decide whether to tell a
/// member an action is free; the allowance is consulted only where nothing
/// is seated, so a member holding all 32 free actions is still charged —
/// and refused, where their reach will not carry it — for the trade that
/// opens somebody's account. Without this field the wallet promises the
/// one write the ledger is about to refuse.
#[test]
fn check_tx_says_when_the_allowance_cannot_cover_a_seating_trade() {
    let core = NodeCore::new(0, dev_genesis(5));
    let key0 = core.replica.state.members[&0].keys[0];
    let seated = edet_state::types::Party::Member(1);
    let fresh = edet_state::types::Party::Key([0xF3; 32]);
    assert!(
        core.replica.state.member_of_key(&[0xF3; 32]).is_none(),
        "the probe's key must name no row, or it tests nothing"
    );

    let between_members = edet_state::Tx::Sale {
        seller: edet_state::types::Party::Member(0),
        buyer: seated,
        amount: 10.0,
        maturity_epochs: 40,
        arb: None,
        offline: None,
    };
    let v = check_tx(&core, &unsigned(between_members, vec![key0]), 60, Some(0));
    assert_eq!(
        v["bond"]["allowance_applies"].as_bool(),
        Some(true),
        "a trade that seats nobody is allowance-covered like any other write"
    );

    let seats_a_row = edet_state::Tx::Sale {
        seller: edet_state::types::Party::Member(0),
        buyer: fresh,
        amount: 10.0,
        maturity_epochs: 40,
        arb: None,
        offline: None,
    };
    let v = check_tx(&core, &unsigned(seats_a_row, vec![key0]), 60, Some(0));
    assert_eq!(
        v["bond"]["allowance_applies"].as_bool(),
        Some(false),
        "a trade naming a key with no row seats one, and a seat is never covered"
    );

    // The position stays private: this says what the DRAFT is, never what
    // the payer can afford, and an unauthenticated caller is told neither.
    let seats = unsigned(seats_a_row_of(&core), vec![key0]);
    let v = check_tx(&core, &seats, 60, None);
    assert!(v["bond"]["allowance_applies"].is_null(), "only a party is told");
    assert!(v["bond"]["amount"].is_number(), "the public half is still served");
}

/// The same seating draft as above, built where a second one is needed.
fn seats_a_row_of(_core: &NodeCore) -> edet_state::Tx {
    edet_state::Tx::Sale {
        seller: edet_state::types::Party::Member(0),
        buyer: edet_state::types::Party::Key([0xF3; 32]),
        amount: 10.0,
        maturity_epochs: 40,
        arb: None,
        offline: None,
    }
}

/// **A claimed key is not a signature.** Executed as if every key the
/// caller named had signed, a dry run reads a named member's private
/// position through every refusal code — the bond gate bills the first
/// signer who can pay. It counts the caller's own key, and any other only
/// with a signature over this envelope.
#[test]
fn check_tx_executes_as_the_signers_who_signed_and_no_one_else() {
    let core = NodeCore::new(0, dev_genesis(5));
    let tx = edet_state::Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 30.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let signed = crate::block::sign_tx(
        crate::block::DEV_CHAIN_ID,
        tx.clone(),
        [3u8; 16],
        30,
        &[crate::block::dev_secret(0), crate::block::dev_secret(1)],
    )
    .expect("sign");

    // Member 0 names member 1 and holds no signature of theirs.
    let claimed = crate::block::SignedTx { signatures: vec![], ..signed.clone() };
    let v = check_tx(&core, &claimed, 60, Some(0));
    assert_eq!(v["ok"].as_bool(), Some(false), "a named co-signer who did not sign is not a signer: {v}");
    assert_eq!(v["code"].as_str(), Some(edet_state::errors::ET_MEM_NOT_SIGNER));

    // A signature that is not member 1's over THIS envelope is no better.
    let mut forged = signed.clone();
    forged.signatures[1] = forged.signatures[0].clone();
    assert_eq!(check_tx(&core, &forged, 60, Some(0))["ok"].as_bool(), Some(false));

    // Member 1's own signature in the request is.
    let v = check_tx(&core, &signed, 60, Some(0));
    assert_eq!(v["ok"].as_bool(), Some(true), "{v}");

    // So is one this node's pending pool already verified over the same
    // digest: the member reviewing an entry the other side opened.
    let digest = signed.id(crate::block::DEV_CHAIN_ID).expect("digest");
    let req = PendingSignReq {
        tx,
        nonce: signed.nonce,
        not_after_epoch: signed.not_after_epoch,
        required: vec![Party::Member(0), Party::Member(1)],
        min_sigs: 2,
        signer: signed.signers[1],
        signature: signed.signatures[1].clone(),
        invite: None,
    };
    let state = core.replica.state.clone();
    let _ = core.pending().sign(&Ed25519, &state, req, 1_000);
    assert!(core.pending().holds_signature(&digest, &signed.signers[1]));
    let v = check_tx(&core, &claimed, 60, Some(0));
    assert_eq!(v["ok"].as_bool(), Some(true), "a signature the pool holds counts: {v}");
}

/// A sealed ledger in which member 1 holds a balance (paid for a covered
/// sale) and a member nobody backs owes member 2 an IOU of 1,000. Member 3
/// validates; the prober, the IOU's debtor, does not. Returns the core, the
/// prober's id and member 1's balance.
fn balance_fixture() -> (NodeCore, u64, f64) {
    let key = |i: u8| crate::block::pubkey_of(&crate::block::dev_secret(i));
    let mut st = edet_state::State::default();
    for i in 0..4u8 {
        st.add_seed_member(vec![key(i)], 25_000.0).expect("founder");
    }
    st.set_consensus_key(3, [0xC3u8; 32]).expect("consensus key");
    st.set_genesis_validator(3, 1).expect("member 3 validates");
    st.params.seal_amounts = 1.0;
    let prober = st.new_account(vec![key(5)]);
    st.place_stake(2, 3, 5_000.0);
    st.begin_block(60);
    let sale = |seller: u64, buyer: u64, amount: f64| edet_state::Tx::Sale {
        seller: Party::Member(seller),
        buyer: Party::Member(buyer),
        amount,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    apply(&mut st, sale(1, 3, 300.0), [61u8; 32], 30, &[key(1), key(3)], 60).expect("member 1 is paid");
    apply(&mut st, sale(2, prober, 1_000.0), [62u8; 32], 30, &[key(2), key(5)], 60).expect("an IOU");
    let pos = edet_state::State::from_minor(st.members[&1].pos);
    (NodeCore::new(0, st), prober, pos)
}

/// **A quote reads no sealed figure its owner did not sign for.** Whether a
/// sale only pays debts down (`sale::pays_down`) reads the BUYER's balance
/// and the seller's book, both sealed to everybody else, and the claimed
/// signers are the draft's author's to write: a member owing an IOU,
/// posting `Sale { seller: itself, buyer: victim }` signed by itself alone,
/// read the victim's exact balance off whether a bisected amount quoted
/// free — and, being unable to pay a bond, off whether the dry run was
/// refused at the gate. Either reading is the schedule's, so both move at
/// the balance or neither does. Once the victim has signed this very
/// envelope, the schedule is the victim's consent to read, and it is quoted.
///
/// Mutations that bite: count the caller as both parties in
/// `quoted_multiple` (the old claimed-signer gate) — the quote moves at the
/// balance; dry-run the original draft instead of `priced_as_class` — the
/// outcome moves there (`ET-MEM-003` against `ET-BND-001`).
#[test]
fn a_sale_quote_does_not_read_a_balance_its_owner_did_not_sign_for() {
    let (mut core, prober, pos) = balance_fixture();
    let unit = core.replica.state.params.bond_unit();
    assert!(pos > 0.0, "the fixture needs a balance to read");
    assert!(!core.replica.state.validators.contains_key(&prober), "and a prober who reads no amount anyway");
    let sale = |amount: f64| edet_state::Tx::Sale {
        seller: Party::Member(prober),
        buyer: Party::Member(1),
        amount,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let (below, above) = (pos / 2.0, pos * 2.0);
    // The schedule itself flips at the buyer's balance: what a probe reads.
    assert_eq!(edet_state::bond::bond_multiple(&core.replica.state, &sale(below)), 0.0);
    assert_eq!(edet_state::bond::bond_multiple(&core.replica.state, &sale(above)), 1.0);

    let own = crate::block::pubkey_of(&crate::block::dev_secret(5));
    let alone = |core: &mut NodeCore, amount: f64| check_tx(core, &unsigned(sale(amount), vec![own]), 60, Some(prober));
    let (b, a) = (alone(&mut core, below), alone(&mut core, above));
    assert_eq!(b["bond"], a["bond"], "the quote does not move at the buyer's balance: {b} / {a}");
    assert_eq!(b["bond"]["amount"].as_f64(), Some(unit), "it is the class's price");
    assert_eq!(b["bond"]["at_most"].as_bool(), Some(true), "and says it is a ceiling");
    assert_eq!((b["ok"].as_bool(), &b["code"]), (a["ok"].as_bool(), &a["code"]), "nor does the outcome: {b} / {a}");
    assert_eq!(b["code"].as_str(), Some(edet_state::errors::ET_BOND_EXHAUSTED), "the gate at the class's price");

    // The buyer's signature over this envelope: the schedule, exactly.
    let signed = |core: &mut NodeCore, amount: f64, n: u8| {
        let stx = crate::block::sign_tx(
            crate::block::DEV_CHAIN_ID,
            sale(amount),
            [n; 16],
            30,
            &[crate::block::dev_secret(5), crate::block::dev_secret(1)],
        )
        .expect("sign");
        check_tx(core, &stx, 60, Some(prober))
    };
    let (b, a) = (signed(&mut core, below, 1), signed(&mut core, above, 2));
    assert_eq!(b["bond"]["amount"].as_f64(), Some(0.0), "free, now that the buyer consented to the reading: {b}");
    assert_eq!(a["bond"]["amount"].as_f64(), Some(unit), "{a}");
    assert!(b["bond"].get("at_most").is_none() && a["bond"].get("at_most").is_none(), "and exact");
}

/// **A seed lowering's quote reads no committed flow its owner did not
/// sign for.** The gate waives a lowering onto the flow committed through
/// the seed member, sealed to everybody else, so a quote or an outcome that
/// moved at that flow would hand it to a caller scanning the wanted
/// declaration across the last step: anonymous, or a member naming the
/// seed member in a draft it signs alone. Both read the step alone and a
/// ceiling, at every point; the seed member and a validator read the
/// schedule, exactly.
///
/// Mutations that bite: price `DeclareSeed` in `bond::public_multiple` by
/// `bond_multiple` — the anonymous scan moves at the floor; count the
/// caller as the seed member in `quoted_multiple` whoever it is — the
/// prober's quote moves; dry-run the original draft instead of
/// `priced_as_class` — the outcome moves (`ET-MEM-003` against the gate).
#[test]
fn a_seed_lowering_quote_does_not_read_the_committed_flow_its_owner_did_not_sign_for() {
    let key = |i: u8| crate::block::pubkey_of(&crate::block::dev_secret(i));
    let mut st = edet_state::State::default();
    // φ off: the fixture measures the served figure, and its stakes are whole.
    st.params.stake_fraction = 1.0;
    st.add_seed_member(vec![key(0)], 100.0).expect("seed member");
    st.add_seed_member(vec![key(1)], 100.0).expect("seed member");
    st.set_consensus_key(0, [0xC0u8; 32]).expect("consensus key");
    st.set_genesis_validator(0, 1).expect("member 0 validates");
    st.params.seal_amounts = 1.0;
    let seller = st.new_account(vec![key(2)]);
    let buyer = st.new_account(vec![key(3)]);
    let prober = st.new_account(vec![key(5)]);
    st.place_stake(0, buyer, 1_000.0);
    st.place_stake(1, buyer, 1_000.0);
    st.begin_block(60);
    apply(
        &mut st,
        edet_state::Tx::Sale {
            seller: Party::Member(seller),
            buyer: Party::Member(buyer),
            amount: 199.4,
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
    let (current, floor) = (st.seed_members[&1], st.seed_floor(1));
    let n = edet_kernel::constants::MAX_INSTALLMENTS;
    assert!(floor > 0 && floor < current - 1, "member 1's seed is drawn in part");
    assert!(((current - floor + 1) as u128) * (n as u128) < current as u128, "and within a step of the declaration");
    let unit = st.params.bond_unit();
    let mut core = NodeCore::new(0, st);
    let wants = [floor - 1, floor, floor + 1];
    let declare = |want: u64| edet_state::Tx::DeclareSeed { member: 1, seed: edet_state::State::from_minor(want) };
    assert_eq!(edet_state::bond::bond_multiple(&core.replica.state, &declare(floor)), 0.0, "the gate waives it");
    assert_eq!(edet_state::bond::bond_multiple(&core.replica.state, &declare(floor + 1)), 1.0, "and only it");

    // Anonymous, and a member who is neither the seed member nor a
    // validator, naming it in a draft signed by itself alone.
    let own = key(5);
    for (who, viewer, signers) in [("anonymous", None, vec![]), ("a prober", Some(prober), vec![own])] {
        let reads: Vec<Value> = wants
            .iter()
            .map(|&w| check_tx(&core, &unsigned(declare(w), signers.clone()), 60, viewer))
            .collect();
        for r in &reads {
            assert_eq!(r["bond"], reads[0]["bond"], "{who}: the quote does not move at the floor: {r}");
            assert_eq!(
                (r["ok"].as_bool(), &r["code"]),
                (reads[0]["ok"].as_bool(), &reads[0]["code"]),
                "{who}: nor does the outcome: {r}"
            );
        }
        assert_eq!(reads[0]["bond"]["amount"].as_f64(), Some(unit), "{who}: it is the class's price");
        assert_eq!(reads[0]["bond"]["at_most"].as_bool(), Some(true), "{who}: and says it is a ceiling");
    }
    // A step is free for everybody, exactly.
    let step = check_tx(&core, &unsigned(declare(current / 2), vec![]), 60, None);
    assert_eq!(step["bond"]["amount"].as_f64(), Some(0.0), "{step}");
    assert!(step["bond"].get("at_most").is_none(), "{step}");

    // The seed member, and a validator, read the schedule exactly.
    let at = |core: &mut NodeCore, viewer: u64, signer: edet_state::types::Key, want: u64| {
        check_tx(core, &unsigned(declare(want), vec![signer]), 60, Some(viewer))
    };
    for (who, viewer, signer) in [("the seed member", 1, key(1)), ("a validator", 0, key(0))] {
        let (on, over) = (at(&mut core, viewer, signer, floor), at(&mut core, viewer, signer, floor + 1));
        assert_eq!(on["bond"]["amount"].as_f64(), Some(0.0), "{who}: free onto the floor: {on}");
        assert_eq!(over["bond"]["amount"].as_f64(), Some(unit), "{who}: bonded above it: {over}");
        assert!(on["bond"].get("at_most").is_none() && over["bond"].get("at_most").is_none(), "{who}: exact");
    }
}

#[test]
fn check_tx_quotes_the_bond_on_rejection_too_and_never_leaks_the_payers_position() {
    let core = NodeCore::new(0, dev_genesis(5));
    // A transaction that fails for an ordinary reason: the quote must
    // still be there, so a refusal can explain the cost it fell short of
    // rather than only naming a code.
    let v = check_tx(
        &core,
        &unsigned(edet_state::Tx::DeclareSeed { member: 4242, seed: 1.0 }, vec![[9u8; 32]]),
        60,
        Some(0),
    );
    assert_eq!(v["ok"].as_bool(), Some(false));
    assert!(v["bond"]["amount"].as_f64().is_some(), "a rejected dry-run must still quote the bond");

    // `/tx/check` takes no viewer, so the reply must carry NOTHING about
    // the payer's own ceiling — those fields ride `full_access` on
    // `/member/:id`, and repeating them here would make this endpoint a
    // probe for any member's headroom (see `check_tx`'s doc comment).
    for leak in ["headroom", "free_remaining", "encumbered", "affordable", "saturated_epochs", "established"] {
        assert!(v["bond"].get(leak).is_none(), "check_tx must not disclose `{leak}` — it is unauthenticated");
    }
}

/// **An outcome is told to the key that signed, to the member that key
/// names, to a validator, and to anybody where nobody signed** (the
/// predicate under `tx_outcome`). A newcomer's key that signed its first
/// purchase reads it by the key credential before it is seated; a member
/// that has since rotated off the signing key still reads it (the retired
/// key names its account); a stranger, an anonymous caller and another key
/// do not.
///
/// Mutation that bites: let `Party::Key` through whatever the signers are,
/// or read the retired key as nobody's.
#[test]
fn an_outcome_is_told_to_the_key_that_signed_and_the_member_it_names() {
    let mut st = dev_genesis(2);
    let member = |st: &mut edet_state::State, i: u8| {
        st.add_seed_member(vec![crate::block::pubkey_of(&crate::block::dev_secret(i))], 1_000.0)
            .expect("a member who validates nothing")
    };
    let (plain, other) = (member(&mut st, 2), member(&mut st, 3));
    assert!(!st.validators.contains_key(&plain) && !st.validators.contains_key(&other));
    let key = |i: u8| crate::block::pubkey_of(&crate::block::dev_secret(i));
    let newcomer = [9u8; 32];
    let signers = [key(2), newcomer];

    assert!(outcome_is_told_to(&st, Some(&Party::Key(newcomer)), &signers), "the key that signed, before it is seated");
    assert!(outcome_is_told_to(&st, Some(&Party::Key(key(2))), &signers), "a seated key reads as itself too");
    assert!(outcome_is_told_to(&st, Some(&Party::Member(plain)), &signers), "the member the signing key names");
    assert!(outcome_is_told_to(&st, Some(&Party::Member(0)), &signers), "a validator, which signed nothing");
    assert!(!outcome_is_told_to(&st, Some(&Party::Member(other)), &signers), "another member");
    assert!(!outcome_is_told_to(&st, Some(&Party::Key([8u8; 32])), &signers), "another key");
    assert!(!outcome_is_told_to(&st, None, &signers), "nobody");
    assert!(outcome_is_told_to(&st, None, &[]), "a crank is nobody's, so anybody's");
    assert!(outcome_is_told_to(&st, Some(&Party::Key([8u8; 32])), &[]), "and a stranger's");

    // The signing key retired by a rotation still names its account.
    let mut rotated = st.clone();
    let fresh = [7u8; 32];
    let row = rotated.members.get_mut(&plain).expect("the member");
    row.keys = vec![fresh];
    row.retired_keys.push(key(2));
    assert!(rotated.is_retired_key(&key(2)), "the fixture: the key signs for nobody now");
    assert!(outcome_is_told_to(&rotated, Some(&Party::Member(plain)), &signers), "after the rotation");
}

/// A sealed ledger in which member 0 is backed for 1,000 by member 1, so a
/// purchase of 1,500 from member 2 books a cover and an IOU.
/// Member 3 validates; member 1 is a bystander to the purchase.
fn booking_fixture() -> edet_state::State {
    let key = |i: u8| crate::block::pubkey_of(&crate::block::dev_secret(i));
    let mut st = edet_state::State::default();
    for i in 0..4u8 {
        st.add_seed_member(vec![key(i)], 25_000.0).expect("founder");
    }
    st.set_consensus_key(3, [0xC3u8; 32]).expect("consensus key");
    st.set_genesis_validator(3, 1).expect("member 3 validates");
    st.params.seal_amounts = 1.0;
    st.place_stake(1, 0, 1_000.0);
    st.begin_block(60);
    st
}

/// **A dry run reports what the sale would book, and only where it
/// reports the outcome**: the cover and the IOU part, read off the row the
/// dry run booked on its copy and
/// equal to what committing it books, served beside `ok` to a party whose
/// co-signer signed this envelope or to a validator, and never to a
/// bystander, an anonymous caller or a party still missing the other's
/// signature. A repayment books nothing and says so.
///
/// Mutations that bite: read `covered` as the row's `original` — cover and
/// IOU no longer sum to the price; serve the figures beside the public
/// quote — the bystander reads the buyer's cover.
#[test]
fn a_dry_run_reports_what_the_sale_would_book_and_only_to_a_party() {
    let st = booking_fixture();
    let key = |i: u8| crate::block::pubkey_of(&crate::block::dev_secret(i));
    let sale = edet_state::Tx::Sale {
        seller: Party::Member(2),
        buyer: Party::Member(0),
        amount: 1_500.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let signed = crate::block::sign_tx(
        crate::block::DEV_CHAIN_ID,
        sale.clone(),
        [9u8; 16],
        30,
        &[crate::block::dev_secret(2), crate::block::dev_secret(0)],
    )
    .expect("sign");

    // What committing it books.
    let mut real = st.clone();
    apply(&mut real, sale.clone(), [77u8; 32], 30, &[key(2), key(0)], 60).expect("the purchase");
    let row = real
        .contracts
        .values()
        .find(|c| c.owed == Owed::Purchase)
        .cloned()
        .expect("the row");
    let from = edet_state::State::from_minor;
    let want = json!({
        "covered": from(row.covered_part()),
        "uncovered": from(row.uncovered),
    });
    assert!(row.uncovered > 0 && row.covered_part() > 0, "both parts: {row:?}");
    assert_eq!(row.covered_part() + row.uncovered, edet_state::State::to_minor(1_500.0), "cover and IOU: the price");
    assert_eq!(row.covered_part() + row.uncovered, row.original, "what the row owes");
    assert_eq!(real.members[&2].pos, row.covered_part(), "the seller is paid the whole cover");

    let core = NodeCore::new(0, st.clone());
    for viewer in [0u64, 2, 3] {
        let v = check_tx(&core, &signed, 60, Some(viewer));
        assert_eq!(v["ok"].as_bool(), Some(true), "{viewer}: {v}");
        assert_eq!(v["booked"], want, "{viewer}: what the dry run booked is what the ledger books: {v}");
    }
    for viewer in [None, Some(1)] {
        let v = check_tx(&core, &signed, 60, viewer);
        assert!(v.get("ok").is_none() && v.get("booked").is_none(), "{viewer:?} is told neither: {v}");
    }
    let alone = check_tx(&core, &unsigned(sale, vec![key(2), key(0)]), 60, Some(2));
    assert_eq!(alone["code"].as_str(), Some(edet_state::errors::ET_MEM_NOT_SIGNER), "{alone}");
    assert!(alone.get("booked").is_none(), "a refusal books nothing: {alone}");

    // The buyer repays the IOU in kind: a sale that only nets, and books
    // nothing.
    let core = NodeCore::new(0, real);
    let repay = crate::block::sign_tx(
        crate::block::DEV_CHAIN_ID,
        edet_state::Tx::repayment(0, 2, 100.0),
        [10u8; 16],
        30,
        &[crate::block::dev_secret(0), crate::block::dev_secret(2)],
    )
    .expect("sign");
    let v = check_tx(&core, &repay, 60, Some(0));
    assert_eq!(v["ok"].as_bool(), Some(true), "{v}");
    assert!(v.get("booked").is_none(), "a repayment books nothing: {v}");
}

/// **A dry run of a purchase made with no node answering tells the split its
/// buyer's count orders**: what committing it books, which no further than
/// what its stretch claims, and none of the cut the buyer's own offline
/// promises below it hold. Member 0, backed for 1,000.00, buys 1,500.00
/// offline twice over: a stretch of 400.00 from its top is told 400.00
/// covered though its cut reaches further; a stretch starting 300.00 above
/// its top, the 300.00 below held by promises not ordered, is told the cut
/// less those 300.00.
///
/// Mutation that bites: apply the dry run's copy with the offline terms
/// dropped in `Checked::finish`; both are told the whole cut covered.
#[test]
fn a_dry_run_tells_the_split_an_offline_purchase_s_count_orders() {
    let st = booking_fixture();
    let key = |i: u8| crate::block::pubkey_of(&crate::block::dev_secret(i));
    let cut = st.capacity_raw_minor(0);
    assert!(cut > 70_000 && cut < 150_000, "fixture: a cut past 700.00 and short of the purchase ({cut})");
    let sale = |lo, hi| edet_state::Tx::Sale {
        seller: Party::Member(2),
        buyer: Party::Member(0),
        amount: 1_500.0,
        maturity_epochs: 30,
        arb: None,
        offline: Some(edet_state::types::OfflineTerms {
            pass_epoch: st.epoch,
            stretch: edet_state::types::Stretch { lo, hi },
        }),
    };
    let from = edet_state::State::from_minor;
    for ((lo, hi), covered) in [((0, 40_000), 40_000), ((30_000, 150_000), cut - 30_000)] {
        let tx = sale(lo, hi);
        let mut real = st.clone();
        apply(&mut real, tx.clone(), [77u8; 32], 30, &[key(2), key(0)], 60).expect("the purchase");
        let row = real.contracts.values().find(|c| c.owed == Owed::Purchase).expect("the row");
        assert_eq!(row.covered_part(), covered, "({lo}, {hi}]: the cover committing it books");
        let signed = crate::block::sign_tx(
            crate::block::DEV_CHAIN_ID,
            tx,
            [11u8; 16],
            30,
            &[crate::block::dev_secret(2), crate::block::dev_secret(0)],
        )
        .expect("sign");
        let v = check_tx(&NodeCore::new(0, st.clone()), &signed, 60, Some(0));
        assert_eq!(
            v["booked"],
            json!({ "covered": from(covered), "uncovered": from(150_000 - covered) }),
            "({lo}, {hi}]: {v}"
        );
    }
}
