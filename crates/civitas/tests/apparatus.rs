//! **The apparatus with no model in it.** A scripted town is lived, its tape
//! replayed, and the two things a person is handed that a model never sees are
//! read off the result: the note that opens a day, and the life the call
//! carries. Nothing here is a claim about what people do — the scripted policy
//! is a fixed policy — only that the harness tells them what it says it tells
//! them.

use edet_civitas::config::{Backend, RunConfig};
use edet_civitas::model::{Model, Scripted};
use edet_civitas::prompt::day_note;
use edet_civitas::run::{replay, Options, Runner};
use edet_civitas::session::compact;

fn config() -> RunConfig {
    let mut cfg = RunConfig::default();
    cfg.model.backend = Backend::Scripted;
    cfg.repo = concat!(env!("CARGO_MANIFEST_DIR"), "/../..").into();
    cfg.population = 12;
    cfg.founders = 4;
    cfg.adopters_at_genesis = Some(6);
    cfg.turn_budget = 400;
    cfg.target_ticks = 45;
    cfg.concurrency = 2;
    cfg.days_kept_whole = 5;
    cfg
}

/// **The wallet's English for `key`** (`payment.iouBuy`), each `{name}`
/// filled with its value, read off `ui/wallet/src/locales/en.json`: what a
/// person is told in the wallet's words is held to them.
fn wallet_en(key: &str, values: &[(&str, &str)]) -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ui/wallet/src/locales/en.json");
    let en: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).expect("en.json")).expect("json");
    let mut text = key
        .split('.')
        .fold(&en, |v, k| &v[k])
        .as_str()
        .unwrap_or_else(|| panic!("en.json has no {key}"))
        .to_string();
    for (name, value) in values {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    assert!(!text.contains('{'), "{key} left unfilled: {text}");
    text
}

#[test]
fn a_scripted_town_is_told_what_falls_due_and_carries_its_old_days_as_memory() {
    let dir = std::env::temp_dir().join(format!("edet-civitas-apparatus-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut model = Scripted;
    let mut runner = Runner::start(config(), &dir, model.name()).expect("a scripted run starts");
    let opts = Options { api_key_file: None, days: None };
    runner
        .live(&mut model, &opts, &mut |_| {})
        .expect("the run lives to the end of its budget");
    let (_, r) = replay(&dir, None).expect("the tape replays");
    let world = r.world;

    // **The note names what falls due.** The scripted policy lends for thirty
    // days from the first day, so by the end of the budget some member owes
    // something that is due within the week, past due, or further off — and
    // whichever it is, the note says so where pilot-3's said nothing.
    assert!(world.st().contracts.values().any(|c| c.outstanding > 0), "the scripted town booked credit");
    let notes: Vec<String> = world
        .persons
        .iter()
        .filter(|p| p.member.is_some())
        .map(|p| day_note(&world, p.index))
        .collect();
    let told = notes.iter().any(|n| {
        n.contains("Falling due on the ledger")
            || n.contains("Past due and unpaid on the ledger")
            || n.contains("other contract(s) on the ledger")
    });
    assert!(told, "no member's note names a debt:\n{}", notes.join("\n---\n"));
    // A debtor's line names what pays it — what it is paid on edet, never a
    // sale paid in cash — and nothing that pays a debt while its debtor is
    // away.
    if let Some(n) = notes.iter().find(|n| n.contains("Falling due on the ledger")) {
        assert!(n.contains(edet_civitas::prompt::DEBTS_PAID_BY), "{n}");
        assert!(!n.contains("any sale"), "{n}");
        assert!(!n.contains("instruction"), "{n}");
    }

    // **The town is told what the ledger has done so far**, and a trade line
    // says how that counterparty has dealt with this person on it. Trust is
    // theirs to give; the evidence is the run's to state.
    assert!(notes.iter().all(|n| n.contains("Edet so far: ")), "a note without the ledger's record");
    // In the wallet's own figures (`/network`: accounts, paid, in default,
    // open) and never against a census of the town no wallet can show.
    let record = edet_civitas::prompt::ledger_record(&world);
    assert!(record.starts_with(&format!("Edet so far: {} account", world.st().members.len())), "{record}");
    assert!(!record.contains("household"), "{record}");
    let trades: Vec<&String> = notes.iter().filter(|n| n.contains("Your trade: ")).collect();
    assert!(!trades.is_empty(), "no member met a trade");
    assert!(
        // Every trade line ends "today." and a sentence of dealings follows it.
        trades.iter().all(|n| n
            .lines()
            .filter(|l| l.starts_with("Your trade: "))
            .all(|l| { l.contains("today. ") && l.trim_end().ends_with('.') })),
        "a trade line without the counterparty's dealings:\n{}",
        trades.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n")
    );
    // A founder's note carries the wallet's own count of the newcomers their
    // standing can seat, which is the line a real wallet opens on.
    let founders: Vec<String> = world
        .persons
        .iter()
        .filter(|p| p.founder)
        .map(|p| day_note(&world, p.index))
        .collect();
    assert!(
        founders
            .iter()
            .any(|n| n.contains("newcomers you can bring in: ") && !n.contains("newcomers you can bring in: 0.")),
        "no founder is told how many newcomers they can seat:\n{}",
        founders.join("\n---\n")
    );
    // The system prompt carries the town's wariness only when asked for it.
    let k = edet_civitas::prompt::Knowledge::load(&config()).expect("the knowledge loads");
    let wary = edet_civitas::prompt::system(&k, "", edet_civitas::config::Tier::Wallet, true, false);
    let plain = edet_civitas::prompt::system(&k, "", edet_civitas::config::Tier::Wallet, false, false);
    assert!(wary[0]["text"].as_str().unwrap().contains("Edet is new in this town"));
    assert!(!plain[0]["text"].as_str().unwrap().contains("Edet is new in this town"));

    // **The phone buzzes.** With `notify_same_day` on, somebody a request
    // reached during the day has a second session on the same tick, and the
    // tape holds it as a day like any other.
    let mut seen = std::collections::BTreeSet::new();
    let mut twice = 0;
    for e in &r.events {
        if let edet_civitas::event::Event::Day { tick, person, .. } = e {
            if !seen.insert((*tick, *person)) {
                twice += 1;
            }
        }
    }
    assert!(twice > 0, "nobody was notified of a request the day it arrived");

    // **A long life is sent as memory before the window and whole inside it.**
    let life = r.lives.iter().max_by_key(|l| l.len()).expect("somebody lived");
    let sent = compact(life, 5);
    assert!(sent.len() < life.len(), "a life of {} messages compacted to {}", life.len(), sent.len());
    let first = sent[0]["content"][0]["text"].as_str().expect("a remembered day is text");
    assert!(first.starts_with("Day ") && first.contains(", as you remember it"), "{first}");
    // Every tool result the call carries answers a call the call carries.
    let mut asked = std::collections::BTreeSet::new();
    for m in &sent {
        for b in m["content"].as_array().into_iter().flatten() {
            match b["type"].as_str() {
                Some("tool_use") => {
                    asked.insert(b["id"].to_string());
                }
                Some("tool_result") => {
                    assert!(asked.contains(&b["tool_use_id"].to_string()), "an orphaned tool result: {b}");
                }
                _ => {}
            }
        }
    }
    // The same life compacts the same way on a resume.
    assert_eq!(sent, compact(life, 5));
    std::fs::remove_dir_all(&dir).ok();
}

/// **A neighbour named by address is seated by that first trade.** Under the
/// older `side` an address with no row was refused at the tool with "that
/// person has no account yet", against a note that said a trade recorded
/// with them would open one; every seat of three pilots was a stranger
/// minted by `new`.
#[test]
fn a_neighbour_named_by_address_is_seated_by_that_first_trade() {
    use edet_civitas::acts::ActResult;
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![0, 6]);
    let errors = std::collections::BTreeMap::new();
    let outsider = 6;
    assert!(world.persons[outsider].member.is_none(), "person 6 is present without an account");
    let address = world.persons[outsider].address();

    // The founder names them by address, as the note tells them they can,
    // for the sale its day draws to them.
    draw(&mut world, 0, outsider, true, 2_000);
    let mut day = Day::new(&world, &errors, 0, 1);
    let a =
        day.call("offer_sale", &json!({ "counterparty": address, "you_are": "seller", "amount": "20.00", "days": 30 }));
    assert!(!a.is_error, "{}", a.text);
    let seen = world.seen_of(0);
    let results = world.run_day(1, 0, &day.acts, seen);
    assert!(matches!(results.as_slice(), [ActResult::Opened { .. }]), "{results:?}");
    // The neighbour's note lists it while it waits, with who sent it, by the
    // name the town has for them.
    let note = day_note(&world, outsider);
    let line = note
        .lines()
        .find(|l| l.contains("sent you: member 0 sells to"))
        .unwrap_or_else(|| panic!("{note}"));
    assert!(line.contains(&address), "{line}");

    // The neighbour signs it from their own wallet, and the row is theirs.
    let mut theirs = Day::new(&world, &errors, outsider, 1);
    let offers: serde_json::Value = serde_json::from_str(&theirs.call("offers", &json!({})).text).expect("a view");
    let reference = offers["awaiting_me"][0]["ref"]
        .as_str()
        .expect("the offer waits for them")
        .to_string();
    // And how it would be paid, as its wallet says it beside a request: a
    // key nobody has backed holds no balance, and its first purchase is
    // covered by the member that invites it, as far as that member's
    // standing reaches (`sale::guarantee`), which only that member reads.
    // Cover costs nobody anything, so the line names no fee, estimate or
    // reserve.
    let cover = offers["awaiting_me"][0]["cover"].as_str().unwrap_or_default();
    let invited = wallet_en("payment.coverGuaranteeBuy", &[("amount", "20.00"), ("seller", "member 0")]);
    assert_eq!(format!("{cover}."), invited, "{offers}");
    let s = theirs.call("sign_offer", &json!({ "ref": reference }));
    assert!(!s.is_error, "{}", s.text);
    let seen = world.seen_of(outsider);
    let results = world.run_day(1, outsider, &theirs.acts, seen);
    let seated = match results.as_slice() {
        [ActResult::Applied { seated, .. }] => seated.clone(),
        other => panic!("the trade did not book: {other:?}"),
    };
    assert_eq!(seated.len(), 1, "one row seated");
    assert_eq!(world.persons[outsider].member, Some(seated[0]), "the row is the neighbour's");
    assert!(world.persons[outsider].introduced_by.is_none(), "nobody was minted for it");

    // Named again, they are a member now, and the offer says so.
    draw(&mut world, 0, outsider, true, 500);
    let mut again = Day::new(&world, &errors, 0, 1);
    let b = again
        .call("offer_sale", &json!({ "counterparty": address, "you_are": "seller", "amount": "5.00", "days": 30 }));
    assert!(!b.is_error, "{}", b.text);
    assert!(
        again
            .acts
            .iter()
            .any(|a| matches!(a, edet_civitas::acts::Act::Offer { ask, .. } if ask.person().is_none())),
        "a member is named as a member"
    );
}

/// **A minted stranger's card is dealt from the deck, seeded**, when the
/// configuration says so: no model writes it, and the same person draws the
/// same card on a resume.
#[test]
fn a_minted_stranger_s_card_is_dealt_from_the_deck() {
    use edet_civitas::config::NewcomerCards;
    use edet_civitas::event::Event;

    let dir = std::env::temp_dir().join(format!("edet-civitas-deck-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cfg = config();
    cfg.newcomer_cards = NewcomerCards::Deck;
    cfg.turn_budget = 150;
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut model = Scripted;
    let mut runner = Runner::start(cfg, &dir, model.name()).expect("a scripted run starts");
    let opts = Options { api_key_file: None, days: None };
    runner.live(&mut model, &opts, &mut |_| {}).expect("the run lives");
    let (_, r) = replay(&dir, None).expect("the tape replays");
    let written: Vec<(usize, String, Option<u64>)> = r
        .events
        .iter()
        .filter_map(|e| match e {
            Event::CardWritten { person, name, exchange, .. } => Some((*person, name.clone(), *exchange)),
            _ => None,
        })
        .collect();
    assert!(!written.is_empty(), "the scripted policy minted nobody");
    for (person, name, exchange) in &written {
        assert!(exchange.is_none(), "person {person}'s card was written by a model");
        assert!(cards.iter().any(|c| &c.name == name), "person {person} holds {name:?}, which is not in the deck");
    }
    // Every minted stranger is a person the offer created, at the base
    // household, with a card the deck holds.
    assert!(written.iter().all(|(p, _, _)| r.world.persons[*p].introduced_by.is_some()));
    std::fs::remove_dir_all(&dir).ok();
}

/// **A member row's risk is the wallet's score on the member's BACKING.** The
/// view serves `backing` beside `capacity`; the residual capacity has the
/// member's own covered debt taken off already, so a score over it counts that
/// debt twice. Read as the member themself, so every figure is exact.
#[test]
fn a_member_row_is_scored_on_its_backing_and_not_on_its_residual() {
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use edet_state::state::State;
    use edet_state::tx::Tx;
    use edet_state::types::{ParamKey, Party};
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    // A founder backs an adopter the only way standing is written — a trade
    // repaid — and then lends to them again, covered this time.
    let (debtor, creditor, term) = {
        let st = world.st();
        let creditor = *st.seed_members.keys().next().expect("a founding seed member");
        let debtor = st
            .members
            .keys()
            .copied()
            .find(|id| !st.seed_members.contains_key(id))
            .expect("a member who is not a seed member");
        (debtor, creditor, st.params.min_maturity_epochs)
    };
    let keys = {
        let st = world.st();
        [st.members[&creditor].keys[0], st.members[&debtor].keys[0]]
    };
    let lend = |world: &mut World, amount: f64| {
        world.d.0.ok(
            Tx::Sale {
                seller: Party::Member(creditor),
                buyer: Party::Member(debtor),
                amount,
                maturity_epochs: term,
                arb: None,
                offline: None,
            },
            &keys,
        );
    };
    lend(&mut world, 100.0);
    world.d.0.ok(Tx::repayment(debtor, creditor, 100.0), &keys);
    let half = State::from_minor(world.st().capacity_of_minor(debtor) / 2);
    assert!(half > 0.0, "the repaid trade must confer standing");
    lend(&mut world, half);
    let person = world.person_of_member(debtor).expect("the debtor is a person of the town");
    let errors = std::collections::BTreeMap::new();
    let mut day = Day::new(&world, &errors, person, 1);
    let rows: serde_json::Value = serde_json::from_str(&day.call("members", &json!({})).text).expect("a view");
    let row = rows["members"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|r| r["id"] == json!(debtor))
        .expect("the debtor's row")
        .clone();
    let st = world.st();
    let m = &st.members[&debtor];
    assert!(st.contracts.values().any(|c| c.debtor == debtor && c.covered), "the scene is about covered credit");
    assert_eq!(row["backing"].as_f64(), Some(st.backing(debtor)));
    assert!(st.backing(debtor) > st.capacity_of(debtor), "backing carries the covered debt the residual took off");
    let score = |b: f64| {
        let r = edet_kernel::risk::member_risk(
            b,
            State::from_minor(m.debt_out),
            State::from_minor(m.rep.d_in_minor),
            State::from_minor(m.rep.d_out_minor),
            st.params.get(ParamKey::RiskK),
            st.params.v_base,
        );
        (r * 100.0).round() / 100.0
    };
    assert_eq!(row["risk"].as_f64(), Some(score(st.backing(debtor))), "{row}");
    assert!(score(st.capacity_of(debtor)) > score(st.backing(debtor)), "the residual reading scores the debt twice");
}

/// **An IOU is paid by a sale to its holder, and by nothing left running.**
/// `repay` offers a sale that only nets: the creditor signs it, the ledger
/// takes it off the IOU and books nothing. More than is owed is refused
/// by the ledger, and the tool says so before anybody is asked. The creditor's
/// standing instruction to co-sign what the debtor offers does not sign it:
/// a repayment says something was delivered, which no device saw. **What is
/// delivered is the day's sale to the creditor**: with none on the debtor's
/// note, or for more than it, the tool refuses; the rest of that sale is paid
/// in cash when the debtor's day ends. Probe 22's cooperative signed two
/// repayments nothing in the town stood behind.
///
/// Mutations that bite: drop the check on the day's sale from the `repay`
/// tool, or what the day's earlier offers put on edet from it; record a
/// repayment in kind as the whole of the day's sale (`recorded_by`).
#[test]
fn an_iou_is_repaid_by_a_sale_the_creditor_signs_and_never_by_an_instruction() {
    use edet_civitas::acts::{Act, ActResult};
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use edet_state::tx::Tx;
    use edet_state::types::{ContractStatus, Party};
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![0, 4]);
    let (creditor, debtor) = (0u64, 4u64);
    let keys = {
        let st = world.st();
        [st.members[&creditor].keys[0], st.members[&debtor].keys[0]]
    };
    let term = world.st().params.min_maturity_epochs;
    let contract = world.st().next_contract;
    world.d.0.ok(
        Tx::Sale {
            seller: Party::Member(creditor),
            buyer: Party::Member(debtor),
            amount: 40.0,
            maturity_epochs: term,
            arb: None,
            offline: None,
        },
        &keys,
    );
    let (c_person, d_person) =
        (world.person_of_member(creditor).expect("a person"), world.person_of_member(debtor).expect("a person"));
    // The debtor's day draws no trade until the test gives it one.
    let sale_to_creditor = |world: &mut World, amount: Option<u64>| {
        let m = &mut world.persons[d_person].money;
        m.sell_to = amount.map(|a| (c_person, a));
        m.sell_carried = false;
        m.buy_from = None;
        m.town_sales.clear();
        m.town_bill_due = None;
    };
    sale_to_creditor(&mut world, None);
    for i in [c_person, d_person] {
        world.economy.purses[i].cash = 100_000;
    }
    let errors = std::collections::BTreeMap::new();

    // The creditor leaves the one instruction there is, naming this debtor.
    let mut day = Day::new(&world, &errors, c_person, 1);
    let set = day.call("set_instruction", &json!({ "kind": "accept_from", "member": debtor, "max_amount": "1000" }));
    assert!(!set.is_error, "{}", set.text);
    let seen = world.seen_of(c_person);
    world.run_day(1, c_person, &day.acts, seen);
    // Nothing that pays a debt can be left behind.
    let mut day = Day::new(&world, &errors, d_person, 1);
    let autopay = day.call("set_instruction", &json!({ "kind": "pay_at_maturity", "contract": contract }));
    assert!(autopay.is_error, "{}", autopay.text);

    // Nobody repays a debt somebody else owes.
    let mut theirs = Day::new(&world, &errors, c_person, 1);
    assert!(
        theirs
            .call("repay", &json!({ "contract": contract, "amount": "40.00" }))
            .is_error
    );

    // More than the IOUs is a new purchase, not a payment, and is not offered.
    let over = day.call("repay", &json!({ "contract": contract, "amount": "50.00" }));
    assert!(over.is_error && over.text.contains("what you owe them in kind comes to 40.00"), "{}", over.text);

    // What it delivers is the day's sale to them: with none, nothing is sent,
    // nor for more than that sale.
    let none = day.call("repay", &json!({ "contract": contract, "amount": "40.00" }));
    assert!(none.is_error && none.text.contains("you sell them nothing today"), "{}", none.text);
    sale_to_creditor(&mut world, Some(3_000));
    let mut day = Day::new(&world, &errors, d_person, 1);
    let short = day.call("repay", &json!({ "contract": contract, "amount": "40.00" }));
    assert!(short.is_error && short.text.contains("today's sale to them, which comes to 30.00"), "{}", short.text);
    assert!(day.acts.is_empty(), "{:?}", day.acts);

    // A sale of 60.00 to them delivers the 40.00, and the other 20.00 of it
    // is paid in cash when the debtor's day ends.
    sale_to_creditor(&mut world, Some(6_000));
    let mut day = Day::new(&world, &errors, d_person, 1);
    let offer = day.call("repay", &json!({ "contract": contract, "amount": "40.00" }));
    assert!(!offer.is_error && !offer.text.contains("would refuse"), "{}", offer.text);
    // The sale is delivered once: a second repayment reaches what is left of it.
    let twice = day.call("repay", &json!({ "contract": contract, "amount": "30.00" }));
    assert!(twice.is_error && twice.text.contains("already put 40.00 on edet. Repay up to 20.00."), "{}", twice.text);
    let cash = (cash_of(&world, d_person), cash_of(&world, c_person));
    let seen = world.seen_of(d_person);
    let opened = world.run_day(1, d_person, &day.acts, seen);
    assert!(matches!(opened.as_slice(), [ActResult::Opened { .. }]), "{opened:?}");
    assert_eq!((cash_of(&world, d_person), cash_of(&world, c_person)), (cash.0 + 2_000, cash.1 - 2_000));
    let sale = world.traded.iter().find(|t| t.seller == d_person).expect("the sale");
    assert!(sale.recorded && sale.amount == 6_000 && sale.off_edet == 2_000, "{sale:?}");

    // The creditor's instruction leaves it waiting for them.
    let (fired, _) = world.fire_instructions(1);
    assert!(fired.is_empty(), "an instruction signed a repayment: {fired:?}");

    // They sign it themself, and the debt is gone with nothing booked.
    let mut day = Day::new(&world, &errors, c_person, 1);
    let offers: serde_json::Value = serde_json::from_str(&day.call("offers", &json!({})).text).expect("a view");
    let reference = offers["awaiting_me"][0]["ref"]
        .as_str()
        .expect("the repayment waits")
        .to_string();
    assert!(
        offers["awaiting_me"][0]["what"]
            .as_str()
            .is_some_and(|w| w.starts_with("repay 40.00")),
        "{offers}"
    );
    assert!(!day.call("sign_offer", &json!({ "ref": reference })).is_error);
    assert!(matches!(day.acts.as_slice(), [Act::Sign { .. }]));
    let booked_before = world.st().next_contract;
    let seen = world.seen_of(c_person);
    let signed = world.run_day(1, c_person, &day.acts, seen);
    assert!(matches!(signed.as_slice(), [ActResult::Applied { contract: None, .. }]), "{signed:?}");
    assert_eq!(world.st().contracts[&contract].status, ContractStatus::Settled);
    assert_eq!(world.st().next_contract, booked_before, "a repayment books nothing");
}

/// **A signer reads what a dry run of the offer books, where amounts are
/// sealed** (`tools::booked`, `cover_line`), as the wallet's request page
/// does (`Requests.svelte::checkPending`, `trade.ts::paymentLine`): a buyer
/// whose balance is served rounded up to a power of two offers a purchase
/// past the cover horizon for less than that bound and more than the
/// balance. The bounds alone say the served balance and at most what its
/// certain half leaves as an IOU; the seller's note and its offers view say
/// instead what the ledger books — the buyer's negative debt, and the rest as
/// an IOU the seller holds alone — and the sale, signed, books exactly that.
/// Probe 22's cooperative, told only the bounds, signed 2,072.82 and was left
/// 854.81 it had not seen.
///
/// Mutations that bite: leave the dry run out of the note's offer line or
/// out of the offers view; dry-run without the viewer's own key; say "at
/// most" of exact figures; read the row's whole `original` as covered.
#[test]
fn a_signer_reads_what_a_dry_run_of_the_offer_books_where_amounts_are_sealed() {
    use edet_civitas::prompt::day_note;
    use edet_civitas::tools::{cover_line, Day};
    use edet_civitas::world::{genesis, World};
    use edet_state::types::Party;
    use serde_json::json;

    let cfg = config();
    assert_eq!(cfg.seal_amounts, 1.0, "amounts are sealed");
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, Vec::new());
    let founders: Vec<usize> = world
        .persons
        .iter()
        .filter(|p| p.founder && !p.anchor)
        .map(|p| p.index)
        .collect();
    let (buyer, seller) = (founders[0], founders[1]);
    let outsider = world
        .persons
        .iter()
        .position(|p| p.member.is_none())
        .expect("somebody with no account");
    let id = |w: &World, i: usize| w.persons[i].member.expect("a member");
    // The buyer earns a balance by seating a neighbour: its standing covers
    // the neighbour's first purchase, and the cover pays it.
    let address = world.persons[outsider].address();
    trade(
        &mut world,
        1,
        buyer,
        outsider,
        json!({ "counterparty": address, "you_are": "seller", "amount": "1132.10", "days": 30 }),
    );
    let balance = world.st().members[&id(&world, buyer)].pos;
    assert!(balance > 0, "the buyer holds a balance: {:?}", world.sales.last());
    // Less than the balance served rounded up, more than the balance, and
    // past the horizon the community covers.
    let bucket = (balance.div_ceil(100)).next_power_of_two() * 100;
    let amount = (balance + bucket) / 2;
    assert!(balance < amount && amount < bucket, "{balance} {amount} {bucket}");
    let days = world.st().params.cover_horizon_epochs() + 1;
    draw(&mut world, buyer, seller, false, amount);
    let errors = std::collections::BTreeMap::new();
    let mut day = Day::new(&world, &errors, buyer, 1);
    let to = id(&world, seller).to_string();
    let a = day.call(
        "offer_sale",
        &json!({ "counterparty": to, "you_are": "buyer", "amount": edet_civitas::fmt_minor(amount), "days": days }),
    );
    assert!(!a.is_error, "{}", a.text);
    let seen = world.seen_of(buyer);
    world.run_day(1, buyer, &day.acts.clone(), seen);

    let fmt = edet_civitas::fmt_minor;
    let named = format!("member {}", id(&world, buyer));
    let pay =
        |key: &str, amount: u64| wallet_en(&format!("payment.{key}"), &[("amount", &fmt(amount)), ("buyer", &named)]);
    let (from_balance, iou) = (pay("balanceSell", balance), pay("iouSell", amount - balance));
    // The bounds alone: the balance as served, and at most what its certain
    // half leaves as an IOU.
    let (awaiting, _) = world.pool.for_party(world.st(), Party::Member(id(&world, seller)));
    let tx = serde_json::to_value(&awaiting.first().expect("the offer waits").1.tx).expect("a tx");
    let bounds = format!("{}.", cover_line(&world, seller, &tx, None).expect("a line"));
    assert!(bounds.starts_with(&pay("balanceSell", amount)), "{bounds}");
    assert!(bounds.ends_with(&pay("iouSellAtMost", amount - bucket / 2)), "{bounds}");
    // The seller's note and its offers view: what the ledger books.
    let note = day_note(&world, seller);
    let line = note
        .lines()
        .find(|l| l.contains("sent you:"))
        .unwrap_or_else(|| panic!("{note}"));
    assert!(line.contains(&from_balance) && line.contains(&iou) && !line.contains("At most"), "{line}");
    let mut day = Day::new(&world, &errors, seller, 1);
    let offers: serde_json::Value = serde_json::from_str(&day.call("offers", &json!({})).text).expect("a view");
    let cover = format!("{}.", offers["awaiting_me"][0]["cover"].as_str().unwrap_or_default());
    assert!(cover.contains(&from_balance) && cover.ends_with(&iou) && !cover.contains("At most"), "{cover}");

    // Signed, the sale books exactly that.
    let reference = offers["awaiting_me"][0]["ref"].as_str().expect("a reference").to_string();
    let s = day.call("sign_offer", &json!({ "ref": reference }));
    assert!(!s.is_error, "{}", s.text);
    let seen = world.seen_of(seller);
    world.run_day(1, seller, &day.acts.clone(), seen);
    let sale = world.sales.last().expect("the sale");
    assert_eq!((sale.balance, sale.covered, sale.iou), (balance, 0, amount - balance), "{sale:?}");
}

/// **A sale on edet is a trade of the day** (`Day::act`): where the town
/// settles the day's trades, an offer of a sale between two people of the
/// town is the trade the opener's day draws with them, on its side of it, for
/// no more than the day's earlier offers left of it. A debtor's sale to its
/// creditor with none behind it would clear what it owes them in kind with
/// nothing delivered, as 8 of probe 22's did, 656.32; it is refused, and so
/// is one beyond the day's sale, a purchase beyond the day's purchase, a sale
/// its buyer's note carries, and any sale in a session the wallet opened for
/// requests. A stranger brought in as "new" has no day the town drew and is
/// offered as asked; in a town that does not settle trades so is every sale.
///
/// Mutations that bite: drop the check from `offer_sale`; leave out what the
/// day's earlier offers put on edet; read the drawn trade on either side;
/// drop the carried or the notified case; hold a "new" stranger to a drawn
/// trade.
#[test]
fn a_sale_on_edet_is_a_trade_of_the_day() {
    use edet_civitas::acts::ActResult;
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use edet_state::tx::Tx;
    use edet_state::types::Party;
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![0, 4]);
    let (creditor, debtor) = (0u64, 4u64);
    let keys = {
        let st = world.st();
        [st.members[&creditor].keys[0], st.members[&debtor].keys[0]]
    };
    let term = world.st().params.min_maturity_epochs;
    world.d.0.ok(
        Tx::Sale {
            seller: Party::Member(creditor),
            buyer: Party::Member(debtor),
            amount: 40.0,
            maturity_epochs: term,
            arb: None,
            offline: None,
        },
        &keys,
    );
    let (c_person, d_person) =
        (world.person_of_member(creditor).expect("a person"), world.person_of_member(debtor).expect("a person"));
    for i in [c_person, d_person] {
        world.economy.purses[i].cash = 100_000;
    }
    let errors = std::collections::BTreeMap::new();
    let offer = |day: &mut Day, to: &str, side: &str, amount: &str| {
        day.call("offer_sale", &json!({ "counterparty": to, "you_are": side, "amount": amount, "days": 30 }))
    };
    let to = creditor.to_string();

    // The debtor's day draws a purchase from its creditor and no sale: a
    // sale to them, which would net the IOU, is refused, and the purchase
    // goes up to what it comes to.
    draw(&mut world, d_person, c_person, false, 5_000);
    let mut day = Day::new(&world, &errors, d_person, 1);
    let none = offer(&mut day, &to, "seller", "30.00");
    assert!(none.is_error && none.text.contains("you sell them nothing today"), "{}", none.text);
    let over = offer(&mut day, &to, "buyer", "60.00");
    assert!(
        over.is_error
            && over.text.contains("today's purchase from")
            && over.text.contains("comes to 50.00. Offer up to 50.00."),
        "{}",
        over.text
    );
    assert!(day.acts.is_empty(), "{:?}", day.acts);
    let whole = offer(&mut day, &to, "buyer", "50.00");
    assert!(!whole.is_error, "{}", whole.text);

    // Its day's sale to them, 30.00: up to it, and once.
    draw(&mut world, d_person, c_person, true, 3_000);
    let mut day = Day::new(&world, &errors, d_person, 1);
    let over = offer(&mut day, &to, "seller", "40.00");
    assert!(over.is_error && over.text.contains("comes to 30.00. Offer up to 30.00."), "{}", over.text);
    let part = offer(&mut day, &to, "seller", "20.00");
    assert!(!part.is_error, "{}", part.text);
    let again = offer(&mut day, &to, "seller", "20.00");
    assert!(again.is_error && again.text.contains("already put 20.00 on edet. Offer up to 10.00."), "{}", again.text);
    let seen = world.seen_of(d_person);
    let opened = world.run_day(1, d_person, &day.acts, seen);
    assert!(matches!(opened.as_slice(), [ActResult::Opened { .. }]), "{opened:?}");
    let sale = world.traded.iter().find(|t| t.seller == d_person).expect("the sale");
    assert!(sale.recorded && sale.amount == 3_000 && sale.off_edet == 1_000, "{sale:?}");

    // A sale its buyer's note carries is the buyer's to record.
    draw(&mut world, d_person, c_person, true, 3_000);
    world.persons[d_person].money.sell_carried = true;
    let mut day = Day::new(&world, &errors, d_person, 1);
    let carried = offer(&mut day, &to, "seller", "10.00");
    assert!(
        carried.is_error && carried.text.contains("is on their note, theirs to record on edet"),
        "{}",
        carried.text
    );

    // A session the wallet opened for requests carries no trade of the day.
    draw(&mut world, d_person, c_person, true, 3_000);
    world.schedule.retain(|&p| p != d_person);
    let mut day = Day::new(&world, &errors, d_person, 1);
    let notified = offer(&mut day, &to, "seller", "10.00");
    assert!(notified.is_error && notified.text.contains("Your wallet opened now"), "{}", notified.text);

    // A stranger brought in as "new" is offered as asked, on a day that
    // draws no trade at all.
    draw(&mut world, c_person, d_person, true, 1_000);
    world.persons[c_person].money.sell_to = None;
    let mut day = Day::new(&world, &errors, c_person, 1);
    let stranger = offer(&mut day, "new", "seller", "20.00");
    assert!(!stranger.is_error, "{}", stranger.text);

    // In a town that does not settle trades, a sale is the people's own.
    world.cfg.economy.settle_unrecorded = false;
    let mut day = Day::new(&world, &errors, d_person, 1);
    let own = offer(&mut day, &to, "seller", "30.00");
    assert!(!own.is_error, "{}", own.text);
}

/// **Who knows and trusts whom is drawn from the world seed**: the same seed
/// founds the same town, another seed another one, and which acquaintances
/// are trusted is drawn on a stream of its own, so the graph of who knows whom
/// does not move with it. Trust is a subset of acquaintance, both ways, and
/// some of the first day's acquaintances are trusted and some are not.
#[test]
fn who_knows_and_trusts_whom_is_drawn_from_the_world_seed() {
    use edet_civitas::world::{genesis, World};

    let mut cfg = config();
    cfg.population = 40;
    cfg.adopters_at_genesis = Some(10);
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let town = |cfg: &RunConfig| World::found(cfg, &genesis(cfg, &cards)).expect("the town is founded");
    let relation = |w: &World| -> Vec<(Vec<usize>, Vec<usize>)> {
        (0..w.persons.len())
            .map(|i| (w.social.neighbours(i), w.social.trusted(i)))
            .collect()
    };
    let first = town(&cfg);
    assert!(first.social.trust_on(), "the default town trusts");
    assert_eq!(relation(&first), relation(&town(&cfg)), "one seed, one town");
    let mut other = cfg.clone();
    other.world_seed += 1;
    assert_ne!(relation(&first), relation(&town(&other)), "another seed, another town");

    let (mut known, mut trusted) = (0, 0);
    for i in 0..first.persons.len() {
        let theirs = first.social.neighbours(i);
        for j in first.social.trusted(i) {
            assert!(theirs.contains(&j), "person {i} trusts {j}, whom they do not know");
            assert!(first.social.trusts(j, i), "{i} trusts {j} and not the other way");
        }
        known += theirs.len();
        trusted += first.social.trusted(i).len();
    }
    assert!(0 < trusted && trusted < known, "{trusted} of {known} acquaintances trusted");

    // With no trust drawn the acquaintances are the same people, and nobody
    // is trusted by anybody.
    let mut untrusting = cfg.clone();
    untrusting.social.trusted_ppm = 0;
    untrusting.social.trust_after_dealings = 0;
    let plain = town(&untrusting);
    assert!(!plain.social.trust_on());
    for i in 0..plain.persons.len() {
        assert_eq!(plain.social.neighbours(i), first.social.neighbours(i), "person {i}'s acquaintances moved");
        assert!(plain.social.trusted(i).is_empty());
    }
}

/// **The note names, in one line, who among the day's people this person
/// knows and trusts, and nobody else**: not an acquaintance they do not
/// trust, not a trusted friend the day did not bring, not a member whose
/// offer waits and whom they do not trust. Dealing often — on the ledger or
/// in cash — is what makes somebody trusted.
#[test]
fn the_note_names_the_day_s_trusted_people_and_nobody_else() {
    use edet_civitas::acts::ActResult;
    use edet_civitas::prompt::{day_note, TRUSTED_LINE};
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use serde_json::json;

    let mut cfg = config();
    // Nobody trusted on the first day: whoever is, is so by what this test
    // does.
    cfg.social.trusted_ppm = 0;
    cfg.social.trust_after_dealings = 2;
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let (me, opener, stranger) = (1usize, 2usize, 3usize);
    let (supplier, customer, friend) = (7usize, 8usize, 9usize);
    // Their own days: only an own day's trades are settled.
    world.open_tick(1, vec![me, opener, stranger]);
    for p in [me, opener, stranger] {
        assert!(world.persons[p].member.is_some(), "person {p} is a member");
    }
    for trusted in [supplier, friend, opener] {
        world.social.deal(me, trusted);
        assert!(!world.social.trusts(me, trusted), "one dealing is not trust");
        world.social.deal(me, trusted);
        assert!(world.social.trusts(me, trusted) && world.social.trusts(trusted, me));
    }
    world.social.meet(me, customer);
    assert!(world.social.knows(me, customer) && !world.social.trusts(me, customer));

    // The day's people: a trusted supplier, a customer they only know, and
    // two offers waiting — one from a member they trust, one from a member
    // they do not.
    let errors = std::collections::BTreeMap::new();
    for from in [opener, stranger] {
        draw(&mut world, from, me, true, 1_000);
        let mut day = Day::new(&world, &errors, from, 1);
        let a = day.call(
            "offer_sale",
            &json!({ "counterparty": format!("member {me}"), "you_are": "seller", "amount": "10.00", "days": 30 }),
        );
        assert!(!a.is_error, "{}", a.text);
        let seen = world.seen_of(from);
        let r = world.run_day(1, from, &day.acts, seen);
        assert!(matches!(r.as_slice(), [ActResult::Opened { .. }]), "{r:?}");
    }
    world.persons[me].money.buy_from = Some((supplier, 1_000));
    world.persons[me].money.sell_to = Some((customer, 1_000));

    let named = |world: &World| -> Vec<String> {
        let note = day_note(world, me);
        let lines: Vec<&str> = note.lines().filter(|l| l.starts_with(TRUSTED_LINE)).collect();
        assert!(lines.len() <= 1, "more than one line of trusted people:\n{note}");
        let mut names: Vec<String> = lines
            .first()
            .map(|l| {
                l[TRUSTED_LINE.len()..]
                    .trim_end_matches('.')
                    .split(", ")
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    };
    let mut want = vec![world.name_of(supplier), world.name_of(opener)];
    want.sort();
    assert_eq!(named(&world), want, "{}", day_note(&world, me));

    // Two of the day's trades with the customer that the town paid in cash,
    // nobody having recorded them on edet, are two dealings, and the
    // customer is trusted too.
    for tick in [1, 2] {
        world.persons[me].money.buy_from = None;
        world.persons[me].money.sell_to = Some((customer, 1_000));
        world.economy.purses[customer].cash = 100_000;
        let seen = world.seen_of(me);
        world.run_day(tick, me, &[], seen);
        assert!(world.settled.iter().any(|s| s.buyer == customer && s.paid), "{:?}", world.settled);
    }
    world.persons[me].money.buy_from = Some((supplier, 1_000));
    world.persons[me].money.sell_to = Some((customer, 1_000));
    let mut want = vec![world.name_of(supplier), world.name_of(opener), world.name_of(customer)];
    want.sort();
    assert_eq!(named(&world), want);

    // A town where trust is no relation names nobody.
    let mut plain = cfg.clone();
    plain.social.trust_after_dealings = 0;
    let mut world = World::found(&plain, &genesis(&plain, &cards)).expect("the town is founded");
    world.open_tick(1, vec![]);
    world.social.deal(me, supplier);
    world.social.deal(me, supplier);
    world.persons[me].money.buy_from = Some((supplier, 1_000));
    assert!(named(&world).is_empty(), "{}", day_note(&world, me));
}

/// **The anchor is seated as the first founder, with the largest seed**, and
/// plays the deck's anchor card at the readme tier with the town's largest
/// household trade; nobody else is dealt that card. A control keeps its seat
/// and its seed, a run that does not ask for one has none, a tape written
/// without one founds the town it recorded, and a run that asks for one from
/// a deck that has none is refused before anything is written.
#[test]
fn the_anchor_is_seated_as_a_founder_with_the_largest_seed() {
    use edet_civitas::config::{deck, load_cards, Tier};
    use edet_civitas::event::Event;
    use edet_civitas::world::{genesis, World};

    let cfg = config();
    let cards = load_cards(&cfg).expect("the deck loads");
    let card = cards.iter().find(|c| c.anchor).expect("the deck holds an anchor card");
    assert!(deck(&cards).iter().all(|c| !c.anchor), "a stranger could be dealt the anchor");
    let seed_of = |w: &World, p: usize| w.st().seed_members[&w.persons[p].member.expect("a member")];

    let world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let anchors: Vec<usize> = world.persons.iter().filter(|p| p.anchor).map(|p| p.index).collect();
    assert_eq!(anchors.len(), 1, "one anchor");
    let a = anchors[0];
    let p = &world.persons[a];
    assert!(p.founder && p.member.is_some(), "the anchor is a founder with an account");
    assert_eq!(p.card_name, card.name);
    assert_eq!(p.tier, Some(Tier::Readme));
    assert_eq!(world.persons.iter().filter(|q| q.card_name == card.name).count(), 1, "the card was dealt again");
    let seed = seed_of(&world, a);
    assert_eq!(seed, cfg.founder_seed_minor * cfg.anchor_seed_pct / 100);
    let founders: Vec<usize> = world.persons.iter().filter(|q| q.founder).map(|q| q.index).collect();
    assert_eq!(founders.len(), cfg.founders as usize);
    for f in founders.iter().filter(|f| **f != a) {
        assert!(seed_of(&world, *f) < seed, "founder {f} holds a seed as large as the anchor's");
    }
    let trade = world.economy.purses[a].trade_pct;
    assert!((0..world.persons.len())
        .filter(|i| *i != a)
        .all(|i| world.economy.purses[i].trade_pct < trade));

    // A control: the honest card, and the same seat and seed.
    let mut control = cfg.clone();
    control.control = true;
    let w = World::found(&control, &genesis(&control, &cards)).expect("the control is founded");
    let ca = w.persons.iter().position(|q| q.anchor).expect("the control has its anchor");
    assert_eq!(w.persons[ca].card_name, "honest trader");
    assert_eq!(seed_of(&w, ca), seed);

    // No anchor asked for: nobody plays the card, and the founders' seeds are
    // one seed.
    let mut none = cfg.clone();
    none.anchor = false;
    let w = World::found(&none, &genesis(&none, &cards)).expect("the town is founded");
    assert!(w.persons.iter().all(|q| !q.anchor && q.card_name != card.name));
    assert!(w.st().seed_members.values().all(|s| *s == cfg.founder_seed_minor));

    // A tape written before there was an anchor reads as the town it wrote.
    let Event::Genesis { chain_id, mut persons } = genesis(&cfg, &cards) else { panic!("a genesis") };
    let text = serde_json::to_string(&Event::Genesis { chain_id, persons: std::mem::take(&mut persons) })
        .expect("a genesis serialises")
        .replace("\"anchor\":true,", "");
    let old: Event = serde_json::from_str(&text).expect("an older genesis reads");
    let w = World::found(&cfg, &old).expect("the older town is founded");
    assert!(w.st().seed_members.values().all(|s| *s == cfg.founder_seed_minor));

    // Asked for from a deck without one, the run is refused at its start.
    let mut bare = cfg.clone();
    bare.cards_path = "crates/swarm/personas/cards.json".into();
    let dir = std::env::temp_dir().join(format!("edet-civitas-anchorless-{}", std::process::id()));
    let refused = Runner::start(bare, &dir, Scripted.name())
        .err()
        .expect("an anchor nobody can play is refused");
    assert!(refused.contains("anchor"), "{refused}");
    assert!(!dir.exists(), "a refused run wrote a tape");
}

/// **The draw puts credit where people know each other and cash where they do
/// not, at the configured share**: of the trades on credit, `acquaintance_ppm`
/// are with somebody the person knows; of the trades in cash, the same share
/// are with a stranger; and `credit_ppm` of all trades go on credit. Without
/// `credit_ppm` the draw is the older one, draw for draw.
#[test]
fn the_draw_s_acquaintance_share_is_honoured() {
    use edet_civitas::config::{deck, load_cards, Household};
    use edet_civitas::world::economy::{Economy, Terms};
    use edet_civitas::world::social::Social;
    use edet_swarm::rng::Rng;

    let cfg = config();
    let s = cfg.social.clone();
    let (credit_ppm, share_ppm) = (s.credit_ppm.expect("the default town draws terms"), s.acquaintance_ppm);
    let names: Vec<String> = deck(&load_cards(&cfg).expect("the deck loads"))
        .iter()
        .map(|c| c.name.clone())
        .cycle()
        .take(60)
        .collect();
    let social = Social::found(&s, 11, &names);
    let mut economy = Economy::new(&cfg.economy, 11);
    for i in 0..names.len() {
        economy.open_purse(i, &Household::default());
    }
    let (mut credit, mut credit_known, mut cash, mut cash_strangers) = (0u64, 0u64, 0u64, 0u64);
    for tick in 1..=300 {
        for (i, n) in economy.open_day(tick, &social, &s, &[]).iter().enumerate() {
            for (draw, terms) in [(n.buy_from, n.buy_terms), (n.sell_to, n.sell_terms)] {
                let Some((j, _)) = draw else { continue };
                assert_ne!(i, j, "a person trades with themself");
                match terms.expect("every trade has its terms") {
                    Terms::Credit => {
                        credit += 1;
                        credit_known += u64::from(social.knows(i, j));
                    }
                    Terms::Cash => {
                        cash += 1;
                        cash_strangers += u64::from(!social.knows(i, j));
                    }
                }
            }
        }
    }
    let share = |part: u64, whole: u64| part as f64 / whole as f64;
    let ppm = |x: u64| x as f64 / 1e6;
    assert!(credit > 3_000 && cash > 2_000, "{credit} on credit, {cash} in cash");
    assert!((share(credit, credit + cash) - ppm(credit_ppm)).abs() < 0.02, "{credit} of {}", credit + cash);
    assert!((share(credit_known, credit) - ppm(share_ppm)).abs() < 0.02, "{credit_known} of {credit}");
    assert!((share(cash_strangers, cash) - ppm(share_ppm)).abs() < 0.02, "{cash_strangers} of {cash}");

    // Without terms the draw is `partner`'s: the same people, and the stream
    // left where `partner` leaves it.
    let mut plain = s.clone();
    plain.credit_ppm = None;
    let (mut x, mut y) = (Rng::seeded(5), Rng::seeded(5));
    for a in 0..names.len() {
        assert_eq!(
            social.trade(&plain, &mut x, a, names.len(), &|_| true),
            social.partner(&plain, &mut y, a, names.len(), &|_| true).map(|j| (j, None))
        );
    }
    assert_eq!(x.next(), y.next(), "the older draw took a different number of draws");
}

/// **Every governed dial is proposable by its name, and no other**: a key
/// the wallet's governance form offers and the harness cannot parse is a door
/// the ledger has and a person cannot reach, and a name the ledger does not
/// govern is refused by name. The seat fraction moves one step from genesis,
/// so the ledger takes it; cover is priced by nothing, so no fee or cap is a
/// dial.
#[test]
fn the_seat_fraction_is_proposable_by_name_and_no_fee_or_cap_is() {
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![0]);
    let errors = std::collections::BTreeMap::new();
    let mut day = Day::new(&world, &errors, 0, 1);
    let a = day.call("propose", &json!({ "kind": "param_change", "key": "SeatFraction", "value": "0.02" }));
    assert!(!a.text.contains("no parameter") && !a.is_error, "SeatFraction: {}", a.text);
    for key in ["CoverFee", "ReserveCap"] {
        let mut day = Day::new(&world, &errors, 0, 1);
        let a = day.call("propose", &json!({ "kind": "param_change", "key": key, "value": "0.01" }));
        assert!(a.text.contains("no parameter"), "{key}: {}", a.text);
    }
}

/// **A day's trade nobody records on edet is paid in cash when the day ends,
/// the buyer to the seller** (`EconomyConfig::settle_unrecorded`). A trade is
/// drawn for one person, so the buyer in a sale never hears of it: pilot-8's
/// sellers, handed no way to be paid, paid their own customers 1,311 times.
#[test]
fn a_day_s_trade_nobody_records_is_paid_in_cash_by_the_buyer() {
    use edet_civitas::world::{genesis, World};

    let cfg = config();
    assert!(cfg.economy.settle_unrecorded, "a fresh configuration settles the day's trades");
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![0]);
    // Member 0 sells 50.00 to person 7 and buys 30.00 from person 8, who hold
    // no account; neither trade is recorded on edet.
    world.persons[0].money.sell_to = Some((7, 5_000));
    world.persons[0].money.buy_from = Some((8, 3_000));
    world.persons[0].money.town_sales.clear();
    for i in [0, 7, 8] {
        world.economy.purses[i].cash = 100_000;
    }
    let seen = world.seen_of(0);
    let results = world.run_day(1, 0, &[], seen);
    assert!(results.is_empty());
    let cash = |i: usize| world.economy.purses[i].cash;
    assert_eq!(cash(0), 100_000 + 5_000 - 3_000, "paid for what it sold, and paid for what it bought");
    assert_eq!(cash(7), 100_000 - 5_000, "the customer paid");
    assert_eq!(cash(8), 100_000 + 3_000, "the supplier was paid");
    assert_eq!(world.settled.len(), 2);
    assert!(world.settled.iter().all(|s| s.paid && s.person == 0), "{:?}", world.settled);
    let told = world.persons[7].news.join("\n");
    assert!(told.contains("in cash for what you bought from them"), "the customer is told: {told}");
    let told = world.persons[0].news.join("\n");
    assert!(told.contains("paid you 50.00 in cash for what you sold them"), "{told}");

    // The trades are spent with the day: a second day settles nothing more.
    let seen = world.seen_of(0);
    world.run_day(1, 0, &[], seen);
    assert_eq!(world.settled.len(), 2, "a trade is settled once");

    // A buyer without the cash does not buy, and the person whose day it was
    // is told; nothing moves.
    world.open_tick(2, vec![0]);
    assert!(world.settled.is_empty(), "a tick keeps its own settlements");
    world.persons[0].money.sell_to = Some((7, 5_000));
    world.persons[0].money.buy_from = None;
    world.persons[0].money.town_sales.clear();
    world.economy.purses[7].cash = 100;
    let before = cash_of(&world, 0);
    let seen = world.seen_of(0);
    world.run_day(2, 0, &[], seen);
    assert_eq!(cash_of(&world, 0), before, "no sale without the buyer's cash");
    assert!(matches!(world.settled.as_slice(), [s] if !s.paid), "{:?}", world.settled);
    let told = world.persons[0].news.join("\n");
    assert!(told.contains("did not have 50.00 in cash"), "{told}");
}

fn cash_of(world: &edet_civitas::world::World, i: usize) -> u64 {
    world.economy.purses[i].cash
}

/// **A trade recorded on edet is not paid in cash, and a party of the day's
/// trade is not paid by hand**: the ledger or the town's cash, never both, and
/// never the seller paying its own customer.
#[test]
fn a_trade_recorded_on_edet_is_not_paid_in_cash_and_its_party_is_not_paid_by_hand() {
    use edet_civitas::acts::ActResult;
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![0]);
    world.persons[0].money.sell_to = Some((1, 2_000));
    world.persons[0].money.buy_from = None;
    world.persons[0].money.town_sales.clear();
    world.economy.purses[0].cash = 100_000;
    world.economy.purses[1].cash = 100_000;
    let errors = std::collections::BTreeMap::new();
    let mut day = Day::new(&world, &errors, 0, 1);
    let by_hand = day.call("pay_cash", &json!({ "to": "1", "amount": "20.00" }));
    assert!(by_hand.is_error, "{}", by_hand.text);
    assert!(by_hand.text.contains("paid in cash by itself when your day ends"), "{}", by_hand.text);
    let offer =
        day.call("offer_sale", &json!({ "counterparty": "1", "you_are": "seller", "amount": "20.00", "days": 30 }));
    assert!(!offer.is_error, "{}", offer.text);
    let acts = day.acts.clone();
    let seen = world.seen_of(0);
    let results = world.run_day(1, 0, &acts, seen);
    assert!(matches!(results.as_slice(), [ActResult::Opened { .. }]), "{results:?}");
    assert_eq!((cash_of(&world, 0), cash_of(&world, 1)), (100_000, 100_000), "the trade went to the ledger");
    assert!(world.settled.is_empty(), "{:?}", world.settled);

    // A hand payment to a party of the day's trade is refused on the world
    // too, not only on the wallet's check, on the person's next own day.
    world.open_tick(2, vec![0]);
    world.persons[0].money.sell_to = Some((1, 2_000));
    let seen = world.seen_of(0);
    let paid = world.run_day(
        2,
        0,
        &[edet_civitas::acts::Act::PayCash { to: 1, amount_minor: 2_000, note: String::new() }],
        seen,
    );
    assert!(matches!(paid.as_slice(), [ActResult::Rejected { .. }]), "{paid:?}");
}

/// **A tape lived before the town settled trades replays as it was lived**:
/// with the setting absent nothing is paid when the day ends and a hand
/// payment to anybody stands.
#[test]
fn a_town_that_does_not_settle_trades_pays_only_by_hand() {
    use edet_civitas::acts::{Act, ActResult};
    use edet_civitas::world::{genesis, World};

    let mut cfg = config();
    cfg.economy.settle_unrecorded = false;
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![0]);
    world.persons[0].money.sell_to = Some((7, 5_000));
    world.persons[0].money.buy_from = None;
    world.economy.purses[0].cash = 100_000;
    world.economy.purses[7].cash = 100_000;
    let seen = world.seen_of(0);
    let results = world.run_day(1, 0, &[Act::PayCash { to: 7, amount_minor: 1_000, note: String::new() }], seen);
    assert!(matches!(results.as_slice(), [ActResult::Paid]), "{results:?}");
    assert_eq!((cash_of(&world, 0), cash_of(&world, 7)), (99_000, 101_000), "the hand payment and nothing else");
    assert!(world.settled.is_empty());
}

/// **A sale somebody with no account draws to a member is the member's
/// purchase to record** (`EconomyConfig::show_town_sales`). Nobody without an
/// account can open an offer, so on the seller's note alone it reached nobody
/// who could put it on edet: the member's note carries it as a purchase, it
/// settles in cash once, at the end of the member's day, and the seller is
/// told the buyer is the one to record it and cannot pay them by hand.
#[test]
fn a_sale_drawn_by_somebody_with_no_account_is_carried_by_its_member_buyer() {
    use edet_civitas::acts::{Act, ActResult};
    use edet_civitas::prompt::{CARRIED_PAID, CARRIED_SELL};
    use edet_civitas::world::{genesis, World, TRADE_CARRIED};

    let cfg = config();
    assert!(cfg.economy.show_town_sales, "a fresh configuration carries town sales to their buyer");
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    // The first tick whose draw has somebody with no account selling to a
    // member.
    let (tick, seller, buyer, amount) = (1..200u64)
        .find_map(|tick| {
            world.open_tick(tick, Vec::new());
            world.persons.iter().find_map(|p| match p.money.sell_to {
                Some((b, amount)) if p.member.is_none() && world.persons[b].member.is_some() => {
                    Some((tick, p.index, b, amount))
                }
                _ => None,
            })
        })
        .expect("in two hundred days somebody with no account sells to a member");
    assert!(world.persons[seller].money.sell_carried, "the seller's sale is carried");
    assert!(
        world.persons[buyer]
            .money
            .town_sales
            .iter()
            .any(|&(s, a, _)| (s, a) == (seller, amount)),
        "the member carries it: {:?}",
        world.persons[buyer].money.town_sales
    );
    // This one trade alone, and the cash to pay it.
    world.persons[buyer].money.town_sales.retain(|&(s, _, _)| s == seller);
    world.persons[buyer].money.buy_from = None;
    world.persons[buyer].money.sell_to = None;
    world.persons[seller].money.buy_from = None;
    for i in [seller, buyer] {
        world.economy.purses[i].cash = 1_000_000;
    }
    // The day is the two people's own: only an own day's trades are settled.
    world.schedule = vec![seller, buyer];

    let note = day_note(&world, buyer);
    let line = format!("you need {} of what {}", edet_civitas::fmt_minor(amount), world.name_of(seller));
    assert!(note.contains(&line), "the member's note names the purchase: {note}");
    assert!(note.contains("If you buy from them, you pay them as you pay any seller"), "{note}");
    let note = day_note(&world, seller);
    assert!(
        note.contains(&format!("{CARRIED_SELL}{CARRIED_PAID}")),
        "the seller is told it is the buyer's to record, and paid in cash unless recorded: {note}"
    );

    // The seller's own day settles nothing of it, and a hand payment to its
    // buyer is refused.
    let seen = world.seen_of(seller);
    let paid = world.run_day(tick, seller, &[Act::PayCash { to: buyer, amount_minor: 100, note: String::new() }], seen);
    assert!(matches!(paid.as_slice(), [ActResult::Rejected { reason }] if reason == TRADE_CARRIED), "{paid:?}");
    assert!(world.settled.is_empty(), "{:?}", world.settled);
    assert_eq!(cash_of(&world, seller), 1_000_000);

    // The member's day pays for it, once.
    let seen = world.seen_of(buyer);
    world.run_day(tick, buyer, &[], seen);
    assert_eq!(cash_of(&world, buyer), 1_000_000 - amount, "the member paid for what it bought");
    assert_eq!(cash_of(&world, seller), 1_000_000 + amount, "the seller was paid");
    assert!(matches!(world.settled.as_slice(), [s] if s.buyer == buyer && s.seller == seller && s.paid));
    let seen = world.seen_of(buyer);
    world.run_day(tick, buyer, &[], seen);
    assert_eq!(world.settled.len(), 1, "a trade is settled once");
}

/// **Off, a sale stays on its seller's note alone**: the world every tape
/// before `show_town_sales` was lived in.
#[test]
fn without_town_sales_a_member_is_not_shown_a_sale_drawn_to_it() {
    use edet_civitas::world::{genesis, World};

    let mut cfg = config();
    cfg.economy.show_town_sales = false;
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    for tick in 1..60 {
        world.open_tick(tick, Vec::new());
        assert!(world
            .persons
            .iter()
            .all(|p| p.money.town_sales.is_empty() && !p.money.sell_carried));
    }
}

/// **A seller with no account is told which side it is on and how it would be
/// paid, as the wallet tells it**: it is shown no member's capacity, so the
/// cover is not known to it rather than nothing (`payment.coverUnknownSell`),
/// in the payment line beside the offer, which says it is selling, never "on
/// credit".
#[test]
fn a_seller_with_no_account_is_shown_the_cover_as_unknown_and_its_side() {
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World, SIDE_SELLING};
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![0, 6]);
    let errors = std::collections::BTreeMap::new();
    let outsider = 6;
    assert!(world.persons[outsider].member.is_none(), "person 6 is present without an account");
    let address = world.persons[outsider].address();

    draw(&mut world, 0, outsider, false, 2_000);
    let mut day = Day::new(&world, &errors, 0, 1);
    let a =
        day.call("offer_sale", &json!({ "counterparty": address, "you_are": "buyer", "amount": "20.00", "days": 30 }));
    assert!(!a.is_error, "{}", a.text);
    let seen = world.seen_of(0);
    world.run_day(1, 0, &day.acts, seen);
    let note = day_note(&world, outsider);
    let line = note
        .lines()
        .find(|l| l.contains("sent you:"))
        .unwrap_or_else(|| panic!("{note}"));
    assert!(line.contains(SIDE_SELLING), "the seller is told it is selling: {line}");
    assert!(!line.contains("on credit"), "{line}");
    let note = edet_civitas::prompt::notified_note(&world, outsider);
    assert!(note.contains(SIDE_SELLING), "{note}");

    let mut theirs = Day::new(&world, &errors, outsider, 1);
    let offers: serde_json::Value = serde_json::from_str(&theirs.call("offers", &json!({})).text).expect("a view");
    let cover = format!("{}.", offers["awaiting_me"][0]["cover"].as_str().unwrap_or_default());
    let buyer = format!("member {}", world.persons[0].member.expect("a member"));
    assert!(cover.ends_with(&wallet_en("payment.coverUnknownSell", &[("buyer", &buyer)])), "{offers}");
    assert!(line.contains(&format!("As it stands: {cover}")), "{line}");
}

/// **A debtor is told what pays its debts on the ledger, and that a sale paid
/// in cash does not**; for a debt to a person, also the repayment that person
/// signs, which in a town that settles a day's trades is that day's sale to
/// them. Pilot-9's note said "what you receive from any sale pays it" in a
/// town that settled most sales in cash: 170 of its 174 debts that fell due
/// unpaid were owed by somebody holding the cash that day.
#[test]
fn a_debtor_is_told_a_cash_sale_pays_nothing_and_a_person_can_be_repaid() {
    use edet_civitas::prompt::{debts_due, DEBTS_PAID_BY, REPAY_A_PERSON, REPAY_BY_TODAYS_SALE};
    use edet_civitas::world::{genesis, World};
    use edet_state::types::{Contract, ContractStatus, Owed};

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![0]);
    let members: Vec<(usize, u64)> = world
        .persons
        .iter()
        .filter_map(|p| p.member.map(|m| (p.index, m)))
        .take(2)
        .collect();
    let [(debtor, d), (_, c)] = members[..] else { panic!("two members") };
    let epoch = world.st().epoch;
    let row = |id: u64, uncovered: u64| Contract {
        id,
        debtor: d,
        creditor: c,
        outstanding: 5_000,
        original: 5_000,
        maturity_epoch: epoch + 2,
        status: ContractStatus::Active,
        created_epoch: epoch,
        accepted_epoch: epoch,
        owed: Owed::Purchase,
        covered: uncovered < 5_000,
        uncovered,
        held: Default::default(),
        pooled: 0,
        sources: Vec::new(),
        arb: None,
        arb_attestations: Default::default(),
        arb_award: 0,
        arb_awarded: false,
        guarantor: None,
        lent: 0,
        send: None,
    };
    // Covered whole: owed to the community, which no repayment in kind pays.
    let id = world.d.0.st.next_contract;
    world.d.0.st.contracts.insert(id, row(id, 0));
    let line = debts_due(&world, debtor);
    assert!(line.contains("to the community") && line.contains(DEBTS_PAID_BY), "{line}");
    assert!(
        !line.contains(REPAY_A_PERSON) && !line.contains(REPAY_BY_TODAYS_SALE),
        "nothing is owed to a person: {line}"
    );
    assert!(!line.contains("any sale"), "{line}");
    // An IOU: owed to the seller, who can be repaid directly.
    world.d.0.st.contracts.insert(id, row(id, 5_000));
    let line = debts_due(&world, debtor);
    assert!(line.contains(DEBTS_PAID_BY) && line.contains(REPAY_BY_TODAYS_SALE), "{line}");
    // A town that draws no day's trades to settle has no sale of the day to
    // repay with.
    world.cfg.economy.settle_unrecorded = false;
    let line = debts_due(&world, debtor);
    assert!(line.contains(REPAY_A_PERSON) && !line.contains(REPAY_BY_TODAYS_SALE), "{line}");
}

/// **A member is told, the week before, that a first purchase it stands
/// behind falls due, and what lands on it unpaid** (`stood_behind_due`, the
/// wallet's `waiting.behindBodySoon`): the covered part still owed, never the
/// IOU beside it, or the whole of a piece carried over, which is not carried
/// again; whatever the debtor is paid pays it down, the member's own purchase
/// from them included. Not past its day, not past the week, not once nothing
/// covered is left, and never to the debtor. Probe 29's inviter read nothing
/// of a newcomer's 395.80 before it fell due, declined the day before a
/// purchase that would have paid 236.64 of it, and the next day owed it.
///
/// Mutations that bite: drop `stood_behind_due` from `debts_due`; drop the
/// window's end; read `outstanding` for every row; say the carried sentence
/// for every row.
#[test]
fn a_member_is_told_a_first_purchase_it_stands_behind_falls_due() {
    use edet_civitas::prompt::{
        debts_due, DUE_SOON_DAYS, STOOD_BEHIND_CARRIED_UNPAID, STOOD_BEHIND_PAID_BY, STOOD_BEHIND_UNPAID,
    };
    use edet_civitas::world::{genesis, World};
    use edet_state::types::{Contract, ContractStatus, Owed};

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![0]);
    let members: Vec<(usize, u64)> = world
        .persons
        .iter()
        .filter_map(|p| p.member.map(|m| (p.index, m)))
        .take(3)
        .collect();
    let [(debtor, d), (inviter, g), (_, holder)] = members[..] else { panic!("three members") };
    let epoch = world.st().epoch;
    let row = |id: u64, due: u64, uncovered: u64| Contract {
        id,
        debtor: d,
        creditor: g,
        outstanding: 5_000,
        original: 5_000,
        maturity_epoch: due,
        status: ContractStatus::Active,
        created_epoch: epoch,
        accepted_epoch: epoch,
        owed: Owed::Purchase,
        covered: uncovered < 5_000,
        uncovered,
        held: Default::default(),
        pooled: 0,
        sources: Vec::new(),
        arb: None,
        arb_attestations: Default::default(),
        arb_award: 0,
        arb_awarded: false,
        guarantor: Some(g),
        lent: 0,
        send: None,
    };
    let first = world.d.0.st.next_contract;
    let insert = |world: &mut World, c: Contract| {
        world.d.0.st.contracts.insert(c.id, c);
    };
    // Covered whole, in two days.
    insert(&mut world, row(first, epoch + 2, 0));
    let note = debts_due(&world, inviter);
    let debtor_name = world.name_of(debtor);
    assert!(
        note.contains(&format!(
            "- contract {first}: the first purchase of {debtor_name}, 50.00 of it covered on your standing, due on day {} (in 2 days).",
            epoch + 2
        )),
        "{note}"
    );
    assert!(note.contains(STOOD_BEHIND_PAID_BY) && note.contains(STOOD_BEHIND_UNPAID), "{note}");
    assert!(!note.contains(STOOD_BEHIND_CARRIED_UNPAID), "{note}");
    assert!(!debts_due(&world, debtor).contains("stand behind"), "the debtor reads its own debt");

    // An IOU beside the cover is its seller's, never the guarantor's.
    insert(&mut world, row(first, epoch + 2, 2_000));
    assert!(debts_due(&world, inviter).contains("30.00 of it covered on your standing"));

    // Past the week, past its day, or nothing covered left: nothing to say.
    for (due, uncovered, status) in [
        (epoch + DUE_SOON_DAYS + 1, 0, ContractStatus::Active),
        (epoch + 2, 0, ContractStatus::Expired),
        (epoch + 2, 5_000, ContractStatus::Active),
    ] {
        let mut c = row(first, due, uncovered);
        c.status = status;
        insert(&mut world, c);
        let note = debts_due(&world, inviter);
        assert!(!note.contains("stand behind"), "{due} {uncovered} {status:?}: {note}");
    }

    // A piece carried over, owed to the member whose negative debt paid the
    // community for it: all of it lands, and no second carry is promised.
    let mut piece = row(first, epoch, 0);
    piece.creditor = holder;
    piece.owed = Owed::Creditor;
    insert(&mut world, piece);
    let note = debts_due(&world, inviter);
    assert!(
        note.contains(&format!(
            "50.00 of it covered on your standing and carried over a term, due on day {epoch} (today)."
        )),
        "{note}"
    );
    assert!(note.contains(STOOD_BEHIND_CARRIED_UNPAID) && !note.contains(STOOD_BEHIND_UNPAID), "{note}");
}

/// **A member is told it stands behind the first purchase of somebody with no
/// account it buys from, and that purchase is read as covered on its
/// standing**: the seller door's window (`Seat.stood`), as the ledger books
/// it, up to what the member paid and as far as it may confer, never "nothing
/// they owe is yours to answer for", and never an IOU for want of cover of
/// the newcomer's own. Spent, the newcomer's own capacity decides again.
///
/// Mutations that bite: say the old line in `dealings_with`; drop the
/// `stood_reach` arm from `tools::split` (the purchase reads all IOU).
#[test]
fn a_first_purchase_a_member_stands_behind_is_said_and_read_as_its_standing() {
    use edet_civitas::prompt::{dealings_with, BUYING_FROM_A_NEWCOMER};
    use edet_civitas::tools::{split, stood_reach};
    use edet_civitas::world::{genesis, World};
    use edet_state::tx::Tx;
    use edet_state::types::Party;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, Vec::new());
    let member = world
        .persons
        .iter()
        .find(|p| p.member.is_some())
        .map(|p| p.index)
        .expect("a member");
    let outsider = world
        .persons
        .iter()
        .find(|p| p.member.is_none())
        .map(|p| p.index)
        .expect("somebody with no account");
    let line = dealings_with(&world, member, outsider, true);
    assert!(line.contains(BUYING_FROM_A_NEWCOMER), "{line}");
    assert!(line.contains("you stand behind their first purchase"), "{line}");
    assert!(!line.contains("yours to answer for"), "{line}");

    // A founder, a seed member, buys from a key with no row, on an IOU.
    let st = world.st();
    let founder = *st.seed_members.keys().next().expect("a seed member");
    let seller = st.members.keys().copied().find(|&id| id != founder).expect("another member");
    let fk = st.members[&founder].keys[0];
    let fresh = [0x5Au8; 32];
    let seated = world.d.0.apply(
        Tx::Sale {
            seller: Party::Key(fresh),
            buyer: Party::Member(founder),
            amount: 40.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        &[fk, fresh],
    );
    assert!(seated.is_ok(), "{seated:?}");
    let st = world.st();
    let n = st.member_of_key(&fresh).expect("the sale seated its seller");
    let reach = stood_reach(st, n).expect("a window stands");
    assert_eq!(reach, edet_state::state::State::to_minor(40.0), "up to the seating, a seed member confers more");
    let nothing = |_: u64, _: &str| 0;
    let read = split(st, Some(seller), Some(n), edet_state::state::State::to_minor(100.0), 30, &nothing);
    assert_eq!((read.covered, read.iou), (reach, edet_state::state::State::to_minor(60.0)), "{read:?}");
    let past = split(st, Some(seller), Some(n), edet_state::state::State::to_minor(100.0), 400, &nothing);
    assert_eq!(past.covered, 0, "nothing past the cover horizon");
}

/// **A guarantee reaches as far as φ of what its member may confer, never
/// the conferrable whole** (`Params::stake_cap`), and the member standing
/// behind a newcomer's first purchase sees it in its own account, as the
/// wallet's My Contracts lists it. Read whole, an inviter or a seller-door
/// sponsor at φ ½ was told twice the cover the ledger books.
///
/// Mutations that bite: read `conferrable_minor` whole in `guarantee_reach`
/// (the reach is the seed, not half of it); drop the list from `my_account`.
#[test]
fn a_guarantee_reaches_phi_of_the_conferrable_and_its_member_sees_it() {
    use edet_civitas::tools::{guarantee_reach, stood_reach, Day};
    use edet_civitas::world::{genesis, World};
    use edet_state::state::State;
    use edet_state::tx::Tx;
    use edet_state::types::Party;
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, Vec::new());
    let st = world.st();
    let founder = *st.seed_members.keys().next().expect("a seed member");
    let seller = st.members.keys().copied().find(|&id| id != founder).expect("another member");
    let conferrable = st.conferrable_minor(founder);
    let phi = st.params.stake_fraction_bounded();
    assert!(phi < 1.0, "the fixture needs a φ below one");
    let half = (conferrable as f64 * phi).floor() as u64;
    assert_eq!(guarantee_reach(st, founder), half, "φ of the conferrable");

    // A seating larger than the reach: the window is capped by φ, not by it.
    // Not the whole seed: a seed member owing all of it has no seed left to
    // cover anything, and the ledger then covers nothing at all.
    let (fk, sk) = (st.members[&founder].keys[0], st.members[&seller].keys[0]);
    let fresh = [0x6Bu8; 32];
    let seating = State::from_minor(half + half / 5);
    world
        .d
        .0
        .apply(
            Tx::Sale {
                seller: Party::Key(fresh),
                buyer: Party::Member(founder),
                amount: seating,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            &[fk, fresh],
        )
        .expect("a seed member buys from a key with no row");
    let n = world.st().member_of_key(&fresh).expect("seated");
    assert_eq!(stood_reach(world.st(), n), Some(half), "capped by φ of the conferrable");

    // Its first purchase books against the founder, who sees it.
    world
        .d
        .0
        .apply(
            Tx::Sale {
                seller: Party::Member(seller),
                buyer: Party::Member(n),
                amount: 50.0,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            &[fresh, sk],
        )
        .expect("the newcomer's first purchase");
    let id = world
        .st()
        .contracts
        .values()
        .find(|c| c.guarantor == Some(founder) && c.debtor == n)
        .map(|c| c.id)
        .expect("the founder stands behind it");
    let person = world.person_of_member(founder).expect("the founder is a person");
    let errors = std::collections::BTreeMap::new();
    let mut day = Day::new(&world, &errors, person, 1);
    let view: serde_json::Value = serde_json::from_str(&day.call("my_account", &json!({})).text).expect("a view");
    let behind = view["first_purchases_you_stand_behind"].as_array().expect("listed");
    assert!(
        behind
            .iter()
            .any(|c| c["id"].as_u64() == Some(id) && c["guarantor"].as_u64() == Some(founder)),
        "{view}"
    );
}

/// **A trade between people who have never met is drawn small, and grows
/// with their dealings** (`SocialConfig::stranger_size_pct`): a quarter of
/// its band between strangers, a third of the way more for each dealing, full
/// once they trust each other; full from the first between people who knew
/// each other before they dealt. A fact of the draw: the same day draws the
/// same people as it would at full size, only the stranger's amount moves.
///
/// Mutations that bite: return 100 from `size_pct` (the stranger's trade is
/// full size); drop the `met_by_dealing` record (a stranger met by trading
/// jumps to full size at once).
#[test]
fn a_trade_between_strangers_is_drawn_small_and_grows_with_their_dealings() {
    use edet_civitas::world::{genesis, World};

    let cfg = config();
    assert_eq!(cfg.social.stranger_size_pct, Some(25), "a fresh configuration draws strangers small");
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let n = world.persons.len();
    let (a, b) = (0..n)
        .flat_map(|a| (0..n).map(move |b| (a, b)))
        .find(|&(a, b)| a != b && !world.social.knows(a, b))
        .expect("two strangers");
    let known = world.social.neighbours(a)[0];
    let s = &cfg.social;
    assert_eq!(world.social.size_pct(s, a, b), 25, "strangers trade small");
    assert_eq!(world.social.size_pct(s, a, known), 100, "acquaintances trade at full size");
    world.social.deal(a, known);
    assert_eq!(world.social.size_pct(s, a, known), 100, "and stay there after they deal");
    world.social.deal(a, b);
    assert_eq!(world.social.size_pct(s, a, b), 50, "one dealing");
    world.social.deal(a, b);
    assert_eq!(world.social.size_pct(s, a, b), 75, "two");
    world.social.deal(a, b);
    assert!(world.social.trusts(a, b));
    assert_eq!(world.social.size_pct(s, a, b), 100, "trusted at three");

    // The draw: the same people on the same day, the stranger's amount small.
    let mut full = cfg.clone();
    full.social.stranger_size_pct = None;
    let mut small = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let mut big = World::found(&full, &genesis(&full, &cards)).expect("the town is founded");
    let (mut strangers, mut acquaintances) = (0, 0);
    for tick in 1..40 {
        small.open_tick(tick, Vec::new());
        big.open_tick(tick, Vec::new());
        for i in 0..n {
            let (x, y) = (small.persons[i].money.buy_from, big.persons[i].money.buy_from);
            assert_eq!(x.map(|t| t.0), y.map(|t| t.0), "day {tick}, person {i}: the same supplier");
            if let (Some((j, s_amt)), Some((_, b_amt))) = (x, y) {
                match small.social.knows(i, j) {
                    true => {
                        assert_eq!(s_amt, b_amt, "an acquaintance's trade is full size");
                        acquaintances += 1;
                    }
                    false => {
                        assert!(s_amt <= b_amt / 4 + 1, "a stranger's trade is a quarter: {s_amt} of {b_amt}");
                        strangers += 1;
                    }
                }
            }
            small.persons[i].money = Default::default();
            big.persons[i].money = Default::default();
        }
    }
    assert!(strangers > 0 && acquaintances > 0, "both kinds drawn: {strangers} {acquaintances}");
}

/// **An offer waiting for a signature is shown with how it would be paid**,
/// in the day's note and in the notification, as the wallet shows it beside
/// a request. Counted ("1 offer(s) are waiting"), the split lived only in the
/// `offers` tool, and pilot-10's signers decided most sales without it.
///
/// Mutation that bites: drop the cover from `prompt::offer_line`; neither
/// note says how it would be paid.
#[test]
fn an_offer_waiting_is_shown_with_how_it_would_be_paid() {
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![0, 6]);
    let errors = std::collections::BTreeMap::new();
    let outsider = 6;
    let address = world.persons[outsider].address();
    draw(&mut world, 0, outsider, true, 2_000);
    let mut day = Day::new(&world, &errors, 0, 1);
    let a =
        day.call("offer_sale", &json!({ "counterparty": address, "you_are": "seller", "amount": "20.00", "days": 30 }));
    assert!(!a.is_error, "{}", a.text);
    let seen = world.seen_of(0);
    world.run_day(1, 0, &day.acts, seen);

    let paid = format!(
        "As it stands: {}",
        wallet_en("payment.coverGuaranteeBuy", &[("amount", "20.00"), ("seller", "member 0")])
    );
    let note = edet_civitas::prompt::day_note(&world, outsider);
    assert!(note.contains("Offers waiting for your signature:\n- member 0"), "{note}");
    assert!(note.contains(&paid), "{note}");
    let notified = edet_civitas::prompt::notified_note(&world, outsider);
    assert!(notified.contains(&paid), "{notified}");
}

/// **A founder is told its share of a default runs the days the ledger
/// gives it**: two terms (`LEG_TERMS`), where the note said one. **And what
/// pays the share first**, once: its own negative debt, at the default,
/// oldest part first, the rest owed to the community as the leg those days
/// are for (`loss::substitution_leg`, §Recourse). Nobody but a founder is
/// told it.
///
/// Mutations that bite: `leg_days` without `LEG_TERMS` (the note says 30);
/// drop `FOUNDER_SHARE_PAID_FIRST` from the founder's first note.
#[test]
fn a_founder_is_told_its_share_of_a_default_runs_two_terms() {
    use edet_civitas::prompt::FOUNDER_SHARE_PAID_FIRST;
    use edet_civitas::world::{genesis, World};

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![0]);
    let note = edet_civitas::prompt::day_note(&world, 0);
    let days = world.st().params.min_maturity_epochs * edet_kernel::constants::LEG_TERMS;
    assert!(
        note.contains(&format!(
            "{FOUNDER_SHARE_PAID_FIRST} which you have {days} days to make good by selling; after them"
        )),
        "{note}"
    );
    assert!(FOUNDER_SHARE_PAID_FIRST.contains("your own negative debt pays your share first, at the default"));
    assert_eq!(note.matches("negative debt pays your share").count(), 1, "said once: {note}");
    assert!(!note.contains("you have one term"), "{note}");
    let member = world
        .persons
        .iter()
        .position(|p| p.member.is_some() && !p.founder)
        .expect("a member");
    assert!(!day_note(&world, member).contains(FOUNDER_SHARE_PAID_FIRST), "told to a member that holds no seed");
}

/// **"new" is refused while the note names a trade partner with no
/// account**, who is named by address instead. Pilot-9's people typed "new"
/// for their own account-less partners on 29 of 30 such offers and minted a
/// stranger in the neighbour's place.
///
/// Mutation that bites: drop the guard in `Day::side`; "new" opens an offer
/// to a stranger.
#[test]
fn new_is_refused_while_the_note_names_a_partner_with_no_account() {
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let everybody: Vec<usize> = (0..world.persons.len()).collect();
    let mut found = None;
    for tick in 1..=30 {
        world.open_tick(tick, everybody.clone());
        found = (0..world.persons.len()).find_map(|i| {
            world.persons[i].member?;
            let t = world
                .trades_of(i)
                .into_iter()
                .find(|t| world.persons[t.other].member.is_none())?;
            Some((tick, i, t.other))
        });
        if found.is_some() {
            break;
        }
    }
    let (tick, member, partner) = found.expect("a member's note names somebody with no account within 30 days");
    let errors = std::collections::BTreeMap::new();
    let mut day = Day::new(&world, &errors, member, tick);
    let a =
        day.call("offer_sale", &json!({ "counterparty": "new", "you_are": "seller", "amount": "20.00", "days": 30 }));
    assert!(a.is_error, "{}", a.text);
    assert!(a.text.contains("Your trade today is with"), "{}", a.text);
    assert!(a.text.contains(&world.persons[partner].address()), "{}", a.text);
    assert!(day.acts.is_empty(), "nothing was offered");
}

/// **An offer whose bond nobody who would sign can bear is not sent**, as a
/// seating's is not: the bond gate bills the first signer with headroom, so
/// every signature would meet the refusal, and the opener is the one told.
///
/// Mutation that bites: the pre-check only for a seating; the offer goes out
/// and waits to be refused.
#[test]
fn an_offer_nobody_can_bond_is_not_sent() {
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![4]);
    // Two members with no standing, and no free allowance for anybody.
    world.d.0.st.params.bond_free_allowance = 0;
    let (a, b) = (world.persons[4].member.expect("person 4 is a member"), world.persons[5].member.expect("and 5"));
    for id in [a, b] {
        assert_eq!(world.st().bond_headroom_minor(id), 0, "member {id} has no headroom");
    }
    let errors = std::collections::BTreeMap::new();
    draw(&mut world, 4, 5, true, 2_000);
    let mut day = Day::new(&world, &errors, 4, 1);
    let r = day.call(
        "offer_sale",
        &json!({ "counterparty": b.to_string(), "you_are": "seller", "amount": "20.00", "days": 30 }),
    );
    assert!(r.is_error, "{}", r.text);
    assert!(r.text.contains("ET-BND-001"), "{}", r.text);
    assert!(r.text.contains("Nothing was sent"), "{}", r.text);
    assert!(day.acts.is_empty(), "nothing waits to be refused");
}

/// **A refused offer promises a cash settlement only where there is one**:
/// the town pays in cash at the day's end a trade of the person's own day
/// with somebody the offer names (`World::session_trades`), and nothing
/// else. A sale with no such trade, or in a notified session, is refused
/// before its bond as no trade of the day (`Day::act`), and promises none;
/// in a town that does not settle trades the person is told to pay in cash
/// themself.
///
/// Mutations that bite: promise the settlement wherever the town settles
/// trades (the town that does not is told of a settlement there is none of);
/// never promise it (the own day's trade is told to pay by hand, which the
/// world refuses).
#[test]
fn a_refused_offer_promises_a_cash_settlement_only_where_there_is_one() {
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use serde_json::json;

    const SETTLES: &str = "Left off the ledger, today's trade with them is paid in cash when your day ends";
    const BY_HAND: &str = "Pay in cash today, or free some capacity";
    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![4]);
    world.d.0.st.params.bond_free_allowance = 0;
    let b = world.persons[5].member.expect("person 5 is a member");
    let outsider = world
        .persons
        .iter()
        .position(|p| p.member.is_none())
        .expect("somebody with no account");
    let errors = std::collections::BTreeMap::new();
    // Person 4 offers member 5 a sale, its note carrying a sale to `with`.
    let offer = |world: &mut World, with: usize| {
        let m = &mut world.persons[4].money;
        m.sell_to = Some((with, 2_000));
        m.buy_from = None;
        m.town_sales.clear();
        let mut day = Day::new(world, &errors, 4, 1);
        let r = day.call(
            "offer_sale",
            &json!({ "counterparty": b.to_string(), "you_are": "seller", "amount": "20.00", "days": 30 }),
        );
        assert!(r.is_error, "{}", r.text);
        r.text
    };
    let told = offer(&mut world, 5);
    assert!(told.contains("ET-BND-") && told.contains(SETTLES), "today's trade with them: {told}");
    let told = offer(&mut world, outsider);
    assert!(
        told.contains("you sell them nothing today") && !told.contains("ET-BND-") && !told.contains(SETTLES),
        "a trade with somebody else: {told}"
    );
    // Notified: the same trade on the money, and no day of its own.
    world.schedule.clear();
    let told = offer(&mut world, 5);
    assert!(
        told.contains("Your wallet opened now") && !told.contains("ET-BND-") && !told.contains(SETTLES),
        "a notified session: {told}"
    );
    // A town that does not settle trades: nothing is paid by itself.
    world.schedule.push(4);
    world.cfg.economy.settle_unrecorded = false;
    let told = offer(&mut world, 5);
    assert!(
        told.contains("ET-BND-") && told.contains(BY_HAND) && !told.contains(SETTLES),
        "a town that does not settle: {told}"
    );
}

fn arriving() -> RunConfig {
    let mut cfg = config();
    cfg.arrivals = edet_civitas::config::Arrivals { count: 4, every_ticks: 3 };
    cfg
}

/// **People who come later are dealt at the founding and arrive one every
/// `every_ticks` days**, chosen from those with no account: the first day's
/// town is the configured population, and nobody with an account arrives.
///
/// Mutation that bites: `arrival_ticks` returning zeros; everybody is there
/// on the first day.
#[test]
fn people_who_come_later_arrive_one_every_few_days_from_those_with_no_account() {
    use edet_civitas::event::Event;
    use edet_civitas::world::genesis;

    let cfg = arriving();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let Event::Genesis { persons, .. } = genesis(&cfg, &cards) else { panic!("a genesis") };
    assert_eq!(persons.len(), cfg.town_size(), "everybody is dealt at the founding");
    let mut later: Vec<(u64, usize)> = persons
        .iter()
        .filter(|p| p.joined_tick > 0)
        .map(|p| (p.joined_tick, p.index))
        .collect();
    later.sort();
    assert_eq!(later.iter().map(|&(t, _)| t).collect::<Vec<_>>(), vec![4, 7, 10, 13], "one every three days");
    assert!(later.iter().all(|&(_, i)| persons[i].member.is_none()), "nobody with an account arrives");
    assert_eq!(persons.iter().filter(|p| p.joined_tick == 0).count(), cfg.population as usize, "the first day's town");
}

/// **Until their day a person is not in the town**: they draw no trade and
/// nobody draws them, their household neither earns nor pays, and their
/// address names nobody; from their day they are drawn like anybody.
///
/// Mutations that bite: drop the presence filter from `Social::trade`; drop
/// the skip in `Economy::open_day`; drop the filter in `World::resolve`.
#[test]
fn nobody_meets_a_person_before_their_day_and_the_town_does_after() {
    nobody_meets_them_before_their_day(arriving());
}

/// The same where the draw names no terms (`Social::partner`).
#[test]
fn nobody_meets_a_person_before_their_day_where_the_draw_names_no_terms() {
    let mut cfg = arriving();
    cfg.social.credit_ppm = None;
    nobody_meets_them_before_their_day(cfg);
}

fn nobody_meets_them_before_their_day(cfg: RunConfig) {
    use edet_civitas::world::{genesis, World};

    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let last = world
        .persons
        .iter()
        .max_by_key(|p| p.joined_tick)
        .map(|p| (p.index, p.joined_tick))
        .unwrap();
    let (late, day) = last;
    let cash = world.economy.purses[late].cash;
    let address = world.persons[late].address();
    let mut drawn_after = false;
    for tick in 1..=day + 40 {
        world.open_tick(tick, Vec::new());
        let here = |i: usize| world.persons[i].joined_tick <= tick;
        for i in 0..world.persons.len() {
            for t in world.trades_of(i) {
                assert!(here(i) && here(t.other), "day {tick}: {i} trades with {} before one of them came", t.other);
                drawn_after |= t.other == late || i == late;
            }
        }
        if tick < day {
            assert_eq!(world.economy.purses[late].cash, cash, "day {tick}: their household is not here yet");
            assert_eq!(world.resolve(&address), None, "day {tick}: their address names nobody yet");
        }
    }
    assert_eq!(world.resolve(&address), Some(late), "once here, they are named");
    assert!(drawn_after, "the town trades with them once they are here");
}

/// A town can only be told to grow from people with no account, at a pace.
#[test]
fn arrivals_need_a_pace_and_somebody_without_an_account() {
    let mut cfg = arriving();
    cfg.arrivals.every_ticks = 0;
    assert!(cfg.check().is_err(), "arrivals with no days between them");
    let mut cfg = arriving();
    cfg.adopters_at_genesis = None;
    assert!(cfg.check().is_err(), "arrivals where everybody has an account");
    assert!(arriving().check().is_ok());
}

/// **Nobody has a day before they come to the town**, whatever would bring
/// them to a wallet: here, bills they cannot meet.
///
/// Mutation that bites: drop the presence filter in `world::schedule::today`.
#[test]
fn nobody_has_a_day_before_they_come_to_the_town() {
    use edet_civitas::world::{genesis, World};

    let mut cfg = arriving();
    cfg.adoption.arrears_minor = 1;
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let (late, day) = world
        .persons
        .iter()
        .max_by_key(|p| p.joined_tick)
        .map(|p| (p.index, p.joined_tick))
        .unwrap();
    world.economy.purses[late].arrears = 10_000;
    world.open_tick(1, Vec::new());
    assert!(world.wants_in(late, 1).is_some(), "their bills would bring them to a wallet");
    assert!(!edet_civitas::world::schedule::today(&world, 1).contains(&late), "but they are not here yet");
    world.open_tick(day, Vec::new());
    assert!(edet_civitas::world::schedule::today(&world, day).contains(&late), "and on their day they are");
}

/// **The budget of days is spread over the run, notified days included.** A
/// person a request reached is lived again that day out of the same budget,
/// so the scheduler leaves room for those days. Paced without them, pilot-11
/// spent a third of its days on notifications on top of the even share: 81%
/// of its budget by day 120 of 180, and 0.12 days a member a day at the end.
/// Here three members are notified every day and the budget still lasts to
/// the target.
///
/// Mutation that bites: drop the notified share from `world::schedule::today`; the
/// budget runs out on day 31 of 40, eight days a day falling to one.
#[test]
fn the_budget_of_days_is_spread_over_the_run_notified_days_included() {
    use edet_civitas::world::{genesis, World};

    let mut cfg = config();
    cfg.population = 20;
    cfg.adopters_at_genesis = Some(16);
    cfg.turn_budget = 200;
    cfg.target_ticks = 40;
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let members: Vec<usize> = world.persons.iter().filter(|p| p.member.is_some()).map(|p| p.index).collect();
    assert!(members.len() > 5 + 3, "the share binds, not the town: {} members", members.len());
    let mut per_tick = Vec::new();
    let mut notified = 0;
    for tick in 1..=cfg.target_ticks {
        let schedule = edet_civitas::world::schedule::today(&world, tick);
        if schedule.is_empty() {
            break;
        }
        world.open_tick(tick, schedule.clone());
        let before = world.turns_used;
        for &p in &schedule {
            let seen = world.seen_of(p);
            world.run_day(tick, p, &[], seen);
        }
        for &p in members.iter().take(3) {
            if world.turns_used < cfg.turn_budget {
                let seen = world.seen_of(p);
                world.run_day(tick, p, &[], seen);
                notified += 1;
            }
        }
        world.close_tick();
        per_tick.push(world.turns_used - before);
    }
    assert_eq!(world.notified_used, notified, "every day of the round is counted as notified, and no other");
    let lived = per_tick.len() as u64;
    let half: u64 = per_tick.iter().take(per_tick.len() / 2).sum();
    assert!(lived >= cfg.target_ticks, "the budget ran out on day {lived} of {}: {per_tick:?}", cfg.target_ticks);
    assert!(half * 100 <= world.turns_used * 60, "{half} of {} days by half-way: {per_tick:?}", world.turns_used);
}

/// **A notified signer is told who sent the offer as a day's trade line
/// tells it**: what the sender is to them, how they have dealt on edet, and,
/// to a seller asked for credit, the buyer's risk figure as the wallet reads
/// it. Without them pilot-11's notified signers decided 1,538 of 1,717
/// offers with no lookup. A buyer asked to sign is not shown the seller's
/// risk: the credit is not theirs to give.
///
/// Mutations that bite: drop `who_to_you`, the dealings or the risk from
/// `prompt::offer_line`; show the risk to a buyer.
#[test]
fn a_notified_signer_is_told_who_sent_it_their_dealings_and_a_buyer_s_risk() {
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![0]);
    let errors = std::collections::BTreeMap::new();
    let (seller, buyer) = (1, 2);
    draw(&mut world, 0, seller, false, 2_000);
    world.persons[0].money.sell_to = Some((buyer, 2_000));
    let mut day = Day::new(&world, &errors, 0, 1);
    for (to, side) in [(seller, "buyer"), (buyer, "seller")] {
        let address = world.persons[to].address();
        let a =
            day.call("offer_sale", &json!({ "counterparty": address, "you_are": side, "amount": "20.00", "days": 30 }));
        assert!(!a.is_error, "{}", a.text);
    }
    let seen = world.seen_of(0);
    world.run_day(1, 0, &day.acts, seen);

    let to_seller = edet_civitas::prompt::notified_note(&world, seller);
    let line = to_seller
        .lines()
        .find(|l| l.starts_with("- member 0"))
        .unwrap_or_else(|| panic!("{to_seller}"));
    assert!(
        line.contains(", who you know, sent you:") || line.contains(", who you have never dealt with, sent you:"),
        "{line}"
    );
    assert!(line.contains("You have never traded with them on edet."), "{line}");
    assert!(
        line.contains("Your wallet reads their risk at 0.") || line.contains("Your wallet reads their risk at 1."),
        "{line}"
    );
    let to_buyer = edet_civitas::prompt::notified_note(&world, buyer);
    let line = to_buyer
        .lines()
        .find(|l| l.starts_with("- member 0"))
        .unwrap_or_else(|| panic!("{to_buyer}"));
    assert!(line.contains("You have never traded with them on edet."), "{line}");
    assert!(!line.contains("risk"), "a buyer is shown the seller's risk: {line}");
}

/// **What two members have done on edet is said by count and by amount**
/// (`dealings_with`), each side's: by count alone probe 9's cooperative had
/// nothing to size what a home may owe by what it paid back. **A notified
/// session is shown the signer's cash** (`notified_note`): declining an offer
/// of a day's trade can be a payment in cash.
///
/// Mutations that bite: drop an amount from any of the five parts; sum the
/// outstanding in place of the booked amount of a settled row; drop the
/// Money line from `notified_note`.
#[test]
fn dealings_say_amounts_and_a_notified_signer_sees_its_cash() {
    use edet_civitas::prompt::{dealings_with, notified_note};
    use edet_civitas::world::{genesis, World};
    use edet_state::types::{ContractStatus, Owed};

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let (me, them) = (1, 2);
    let (a, b) = (world.persons[me].member.expect("a member"), world.persons[them].member.expect("a member"));
    let epoch = world.st().epoch;
    let rows = [
        (b, a, 3_000, ContractStatus::Settled),
        (b, a, 2_000, ContractStatus::Settled),
        (b, a, 1_500, ContractStatus::Active),
        (b, a, 700, ContractStatus::Expired),
        (a, b, 1_200, ContractStatus::Settled),
        (a, b, 400, ContractStatus::Active),
    ];
    for (n, (debtor, creditor, amount, status)) in rows.into_iter().enumerate() {
        let id = 9_000 + n as u64;
        let mut c = row(id, debtor, creditor, amount, status, Owed::Creditor, false, amount, epoch + 30);
        if status == ContractStatus::Settled {
            c.outstanding = 0;
        }
        world.d.0.st.contracts.insert(id, c);
    }
    let dealt = dealings_with(&world, me, them, false);
    for part in [
        "hey have paid you 2 time(s) on edet, 50.00 in all",
        "they are past due on 1 debt(s) to you, 7.00",
        "they owe you 1 open contract(s), 15.00 in all",
        "you have paid them 1 time(s), 12.00 in all",
        "you owe them 1, 4.00 in all",
    ] {
        assert!(dealt.contains(part), "{part}: {dealt}");
    }

    world.economy.purses[me].cash = 12_345;
    let note = notified_note(&world, me);
    assert!(note.contains("Money: you hold 123.45 in cash.\n"), "{note}");
}

/// A contract row, as the ledger writes one, for the notes' tests to place.
#[allow(clippy::too_many_arguments)]
fn row(
    id: u64,
    debtor: u64,
    creditor: u64,
    outstanding: u64,
    status: edet_state::types::ContractStatus,
    owed: edet_state::types::Owed,
    covered: bool,
    uncovered: u64,
    maturity_epoch: u64,
) -> edet_state::types::Contract {
    edet_state::types::Contract {
        id,
        debtor,
        creditor,
        outstanding,
        original: outstanding,
        maturity_epoch,
        status,
        created_epoch: 0,
        accepted_epoch: 0,
        owed,
        covered,
        uncovered,
        held: Default::default(),
        pooled: 0,
        sources: Vec::new(),
        arb: None,
        arb_attestations: Default::default(),
        arb_award: 0,
        arb_awarded: false,
        guarantor: None,
        lent: 0,
        send: None,
    }
}

/// **A carried row is said as the carry it is, to its debtor and to its
/// holder** (`sale::carry`, `Contract::carried`), in the wallet's words
/// (`contracts.carriedTitle`, `carriedTitleHolder`, `myWallet.parkedNote`):
/// the debtor is told it was paid to the community from a member's negative
/// debt, is owed to that member for one more term, what pays it, and what
/// becomes of it unpaid — never "X to <holder>" among the debts falling due,
/// an IOU like any other; the holder is told part of its negative debt paid
/// it and is owed back for a term — never one more open contract — and,
/// beside its balance, that negative debt held past its date may carry one.
/// An ordinary IOU beside it is said as it always was.
///
/// The levy beside the balance is said in its order, as the wallet says it
/// (`myWallet.debtHelpKeeps`): the note said a holder was lent "in proportion
/// to what you hold that day", which is true of nobody but a seed member. And
/// it lends to whoever stood behind a default, not to a seed member alone, as
/// what it owes back is said (`myWallet.leviedBody`): an inviter, or the member
/// that bought from a newcomer, owes a share too (`loss::substitute_guarantor`).
///
/// Mutations that bite: drop `!c.carried()` from the note's falling-due
/// filter (the carried row is listed there); drop the carried group; drop
/// `!c.carried()` from `dealings_with`'s open contracts (the holder reads "1
/// open contract(s)"); drop the holder's carried line or `PARKED_CARRIES`;
/// put back the levy's old sentence, or "a seed member" in it or in the line
/// of what is owed back.
#[test]
fn a_carried_row_is_said_as_the_carry_to_its_debtor_and_its_holder() {
    use edet_civitas::prompt::{
        dealings_with, debts_due, CARRIED_FOR_YOU, CARRIED_OVER, PARKED_CARRIES, REPAY_BY_TODAYS_SALE,
    };
    use edet_civitas::world::{genesis, World};
    use edet_state::types::{ContractStatus, Owed};

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![0]);
    let person_of = |w: &World, m: u64| w.person_of_member(m).expect("a member's person");
    let (debtor, holder) = (person_of(&world, 4), person_of(&world, 5));
    let epoch = world.st().epoch;
    let carried_id = world.d.0.st.next_contract;
    let iou_id = carried_id + 1;
    let st = &mut world.d.0.st;
    // The carried piece, due within the week, and an ordinary IOU of the
    // same debtor to the same holder, due the same day.
    let carried = row(carried_id, 4, 5, 4_000, ContractStatus::Active, Owed::Creditor, true, 0, epoch + 3);
    assert!(carried.carried(), "the row the ledger writes for a carry");
    st.contracts.insert(carried_id, carried);
    st.contracts
        .insert(iou_id, row(iou_id, 4, 5, 1_000, ContractStatus::Active, Owed::Creditor, false, 1_000, epoch + 3));
    st.next_contract = iou_id + 1;
    let m = st.members.get_mut(&5).expect("the holder's row");
    m.pos = 2_500;
    m.pos_parts = vec![(epoch, 2_500)];

    let note = debts_due(&world, debtor);
    let holder_name = world.name_of(holder);
    assert!(note.contains(CARRIED_OVER), "the debtor is told what a carried row is: {note}");
    let line = format!("- contract {carried_id}: 40.00 to {holder_name}, due on day {} (in 3 days).\n", epoch + 3);
    assert!(note.contains(&line), "the carried row, owed to its holder: {note}");
    let (carry, falling) = note.split_once("Falling due on the ledger:\n").expect("the IOU falls due");
    assert!(carry.contains(&line), "{note}");
    assert!(!falling.contains(&format!("contract {carried_id}:")), "the carried row is said as an IOU: {note}");
    assert!(falling.contains(&format!("- contract {iou_id}: 10.00 to {holder_name}, due on day")), "{note}");
    assert!(note.contains(REPAY_BY_TODAYS_SALE), "{note}");
    assert_eq!(note.matches(CARRIED_OVER).count(), 1, "said once: {note}");

    let theirs = debts_due(&world, holder);
    assert!(
        theirs.contains(&format!(
            "Owed to you, carried over: 1 contract(s), 40.00 in all, the next due on day {}. {CARRIED_FOR_YOU}\n",
            epoch + 3
        )),
        "the holder is told its negative debt paid for it: {theirs}"
    );
    assert!(theirs.contains(PARKED_CARRIES), "beside the balance: {theirs}");
    // And the levy in its order, as the wallet says it: a holder that is no
    // seed member is not lent "in proportion to what you hold".
    assert!(
        theirs.contains(
            "lent a slice each day by the community's reserve, then seed members' negative debt, then the parts of \
             anyone's negative debt past their date, then everyone's in proportion to what each holds"
        ),
        "{theirs}"
    );
    assert!(!theirs.contains("in proportion to what you hold that day"), "{theirs}");
    assert!(
        theirs.contains("when the member that stood behind a covered default leaves its share unpaid past its date"),
        "{theirs}"
    );
    assert!(!theirs.contains("seed member leaves"), "{theirs}");
    world.d.0.st.members.get_mut(&5).expect("the holder's row").levied = 1_500;
    let theirs = debts_due(&world, holder);
    assert!(
        theirs.contains(
            "Owed back to you: 15.00 — what your negative debt lent to cover a share of a default left unpaid by the \
             member that stood behind it; it comes back as that member pays, by selling, and as the defaulter pays \
             through it.\n"
        ),
        "{theirs}"
    );
    let dealt = dealings_with(&world, holder, debtor, false);
    assert!(
        dealt.contains("part of your negative debt paid the community for 1 of their debt(s) that fell due unpaid"),
        "{dealt}"
    );
    assert!(dealt.contains("hey owe you 1 open contract(s)"), "the IOU is one open contract: {dealt}");

    // Only the carry: no open contract to the holder at all.
    world.d.0.st.contracts.remove(&iou_id);
    let dealt = dealings_with(&world, holder, debtor, false);
    assert!(!dealt.contains("open contract"), "a carried row read as a loan: {dealt}");
    let note = debts_due(&world, debtor);
    assert!(!note.contains("Falling due on the ledger"), "{note}");
    assert!(note.contains(CARRIED_OVER) && note.contains(REPAY_BY_TODAYS_SALE), "{note}");
}

/// **The ledger's record is the wallet's record line**, its figures as the
/// node counts them (`/network`: `members`, `members_in_default`,
/// `contracts_paid`, `contracts_cured`, `contracts_open`) and its sentence as
/// the wallet words them (`community.record`, `recordOne`; where the wallet
/// shows `recordNone`, the first day's words). In default are the members
/// whose open default (`rep.open_default`, their expired rows, legs and all)
/// is above dust, never rows: one purchase that defaults is the seller's
/// remnant, a piece per seed member and their legs, and counted by row the
/// record said "4 in default" of one default. A seed member whose only
/// default is its own leg past its date is in default, as the node counts it;
/// a leg is in none of the contract figures.
///
/// Mutations that bite: count expired rows (the line says 4 in default);
/// count members by their expired rows legs aside (the seed member owing its
/// leg is left out, and the legs-only town reads none); let a leg into the
/// paid or the open count; drop the one-contract wording; show the first
/// day's words while a contract is open (`paid == 0 && defaulted == 0`).
#[test]
fn the_ledger_record_is_the_wallet_s_record_line() {
    use edet_civitas::prompt::ledger_record;
    use edet_civitas::world::{genesis, World};
    use edet_state::types::{Contract, ContractStatus as S, Owed};

    // Rows placed as the ledger leaves them, each member's open default the
    // sum of its expired rows (`invariants`).
    fn place(world: &mut World, rows: Vec<Contract>) {
        let st = &mut world.d.0.st;
        for c in rows {
            st.contracts.insert(c.id, c);
        }
        let mut in_default: std::collections::BTreeMap<u64, u64> = Default::default();
        for c in st.contracts.values().filter(|c| c.status == S::Expired) {
            *in_default.entry(c.debtor).or_default() += c.outstanding;
        }
        for (id, m) in st.members.iter_mut() {
            m.rep.open_default = in_default.get(id).copied().unwrap_or(0);
        }
    }

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let town = || {
        let mut w = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
        w.open_tick(1, vec![0]);
        w
    };
    let mut world = town();
    let dust = world.st().params.dust_minor();
    assert!(dust > 0, "the ledger's dust");
    let accounts = world.st().members.len();
    let first = world.d.0.st.next_contract;
    place(
        &mut world,
        vec![
            // Member 4's purchase from member 5 defaulted: the remnant, a
            // piece for each of seed members 0 and 1, and their legs, seed
            // member 0's past its date.
            row(first, 4, 5, 1_000, S::Expired, Owed::Creditor, false, 1_000, 2),
            row(first + 1, 4, 0, 2_000, S::Expired, Owed::Creditor, true, 0, 2),
            row(first + 2, 4, 1, 2_000, S::Expired, Owed::Creditor, true, 0, 2),
            row(first + 3, 0, 0, 2_000, S::Expired, Owed::Community, false, 2_000, 2),
            row(first + 4, 1, 1, 2_000, S::Active, Owed::Community, false, 2_000, 60),
            // Member 5 owes dust in default.
            row(first + 5, 5, 4, dust, S::Expired, Owed::Creditor, false, dust, 2),
            // One paid, one paid late, one open.
            row(first + 6, 2, 3, 0, S::Settled, Owed::Purchase, true, 0, 2),
            row(first + 7, 3, 2, 0, S::Cured, Owed::Purchase, true, 0, 2),
            row(first + 8, 2, 4, 1_500, S::Active, Owed::Purchase, true, 0, 40),
            // A leg paid: no contract through edet either.
            row(first + 9, 0, 0, 0, S::Settled, Owed::Community, false, 0, 2),
        ],
    );
    assert_eq!(
        ledger_record(&world),
        format!(
            "Edet so far: {accounts} accounts, 2 of them in default · 2 contracts paid through edet, 1 of them late · \
             1 open.\n"
        )
    );

    // A town whose only row fallen due unpaid is a seed member's leg: that
    // member is in default, and nothing was paid or is open.
    let mut legs_only = town();
    place(&mut legs_only, vec![row(first, 0, 0, 2_000, S::Expired, Owed::Community, false, 2_000, 2)]);
    assert_eq!(
        ledger_record(&legs_only),
        format!(
            "Edet so far: {accounts} accounts, 1 of them in default · 0 contracts paid through edet, 0 of them late \
             · 0 open.\n"
        )
    );

    // One contract paid, in the wallet's own words for one.
    let mut one = town();
    place(&mut one, vec![row(first, 2, 3, 0, S::Settled, Owed::Purchase, true, 0, 2)]);
    assert_eq!(
        ledger_record(&one),
        format!(
            "Edet so far: {accounts} accounts, 0 of them in default · 1 contract paid through edet, 0 late · 0 open.\n"
        )
    );

    // Nothing fallen due and one contract open: the wallet shows its record,
    // not the first day's line.
    let mut open = town();
    place(&mut open, vec![row(first, 2, 4, 1_500, S::Active, Owed::Purchase, true, 0, 40)]);
    assert_eq!(
        ledger_record(&open),
        format!(
            "Edet so far: {accounts} accounts, 0 of them in default · 0 contracts paid through edet, 0 of them late \
             · 1 open.\n"
        )
    );

    // Where the wallet shows none, the first day's words: an open leg and a
    // leg paid at once are no contract through edet.
    let mut none = town();
    place(
        &mut none,
        vec![
            row(first, 1, 1, 2_000, S::Active, Owed::Community, false, 2_000, 60),
            row(first + 1, 0, 0, 0, S::Settled, Owed::Community, false, 0, 2),
        ],
    );
    assert_eq!(
        ledger_record(&none),
        format!(
            "Edet so far: {accounts} account(s) on it; no debt recorded on it has yet fallen due, so nobody here has \
             seen it paid or unpaid (0 open).\n"
        )
    );
}

/// **The anchor is on its share of the town's trades, and no other draw
/// moves** (`SocialConfig::anchor_ppm`): of the purchases each person's day
/// draws, that share is from the anchor, and of the sales that share to it,
/// in place of the person the draw named, on credit where the town draws
/// terms and sized by the same bands; the anchor's own draws, every draw's
/// presence and every raw size are what they are without it; nobody trades
/// with themself, nobody with an anchor not yet in the town, and the world
/// wires it to the anchor its genesis seated.
///
/// Mutations that bite: draw the anchor's coin from the person's own stream
/// (the other draws move); drop the credit terms; drop `a != i` (the anchor
/// trades with itself); drop the substitution (the share is nothing); drop
/// `economy.anchor` in `World::found` (no note names the anchor).
#[test]
fn the_anchor_is_on_its_share_of_the_town_s_trades_and_no_other_draw_moves() {
    use edet_civitas::config::{deck, load_cards, Household};
    use edet_civitas::world::economy::{Economy, Terms, PPM};
    use edet_civitas::world::social::Social;

    let cfg = config();
    let mut plain = cfg.social.clone();
    // Sizes the same for anybody, so a trade moved to the anchor keeps the
    // size its draw gave it.
    plain.stranger_size_pct = None;
    let mut with = plain.clone();
    with.anchor_ppm = 600_000;
    let names: Vec<String> = deck(&load_cards(&cfg).expect("the deck loads"))
        .iter()
        .map(|c| c.name.clone())
        .cycle()
        .take(60)
        .collect();
    let social = Social::found(&plain, 11, &names);
    let town = |anchor: Option<usize>| {
        let mut e = Economy::new(&cfg.economy, 11);
        for i in 0..names.len() {
            e.open_purse(i, &Household::default());
        }
        e.anchor = anchor;
        e
    };
    let (mut before, mut after, mut none) = (town(Some(0)), town(Some(0)), town(None));
    let (mut moved, mut could) = (0u64, 0u64);
    for tick in 1..=300 {
        let b = before.open_day(tick, &social, &plain, &[]);
        let a = after.open_day(tick, &social, &with, &[]);
        let n = none.open_day(tick, &social, &with, &[]);
        assert_eq!(format!("{b:?}"), format!("{n:?}"), "off, or with no anchor, the draw is the draw");
        assert_eq!(format!("{:?}", b[0]), format!("{:?}", a[0]), "the anchor's own draws moved");
        for (i, (x, y)) in b.iter().zip(&a).enumerate().skip(1) {
            for ((was, was_terms), (is, is_terms)) in [
                ((x.buy_from, x.buy_terms), (y.buy_from, y.buy_terms)),
                ((x.sell_to, x.sell_terms), (y.sell_to, y.sell_terms)),
            ] {
                let (Some((j0, amount0)), Some((j1, amount1))) = (was, is) else {
                    assert_eq!(was.is_some(), is.is_some(), "whether person {i} trades moved");
                    continue;
                };
                assert_eq!(amount0, amount1, "a size moved");
                assert_ne!(j1, i, "a person trades with themself");
                if j0 != 0 {
                    could += 1;
                }
                if j1 != j0 {
                    assert_eq!(j1, 0, "moved to somebody but the anchor");
                    assert_eq!(is_terms, Some(Terms::Credit), "the anchor's trade is on credit");
                    moved += 1;
                } else if j0 == 0 {
                    // Drawn with the anchor already, and maybe its share too.
                    assert!(is_terms == was_terms || is_terms == Some(Terms::Credit), "{was_terms:?} {is_terms:?}");
                } else {
                    assert_eq!(was_terms, is_terms);
                }
            }
        }
    }
    let share = moved as f64 / could as f64;
    assert!(could > 5_000, "{could} trades");
    assert!((share - with.anchor_ppm as f64 / PPM as f64).abs() < 0.02, "{moved} of {could} moved to the anchor");

    // Nobody trades with an anchor that has not come to the town.
    let mut later = town(Some(0));
    let mut present = vec![true; names.len()];
    present[0] = false;
    for tick in 1..=30 {
        for n in later.open_day(tick, &social, &with, &present) {
            assert!(n.buy_from.is_none_or(|(j, _)| j != 0) && n.sell_to.is_none_or(|(j, _)| j != 0));
        }
    }

    // The world wires it to the anchor its genesis seated: at a share of
    // everybody, every trade anybody else draws is with the anchor, on
    // credit, and a member's note names the anchor's supply.
    use edet_civitas::world::{genesis, World};
    let mut c = cfg.clone();
    c.social.anchor_ppm = 1_000_000;
    let cards = load_cards(&c).expect("the deck loads");
    let mut world = World::found(&c, &genesis(&c, &cards)).expect("the town is founded");
    let anchor = world.persons.iter().position(|p| p.anchor).expect("an anchor");
    let line = format!("of what {}", world.name_of(anchor));
    let mut named = false;
    for tick in 1..60u64 {
        world.open_tick(tick, Vec::new());
        for p in world.persons.iter().filter(|p| p.index != anchor) {
            let m = &p.money;
            for (draw, terms) in [(m.buy_from, m.buy_terms), (m.sell_to, m.sell_terms)] {
                if let Some((j, _)) = draw {
                    assert_eq!((j, terms), (anchor, Some(Terms::Credit)), "person {} on day {tick}", p.index);
                }
            }
        }
        named |= (0..world.persons.len())
            .filter(|&i| i != anchor && world.persons[i].member.is_some())
            .any(|i| {
                let note = edet_civitas::prompt::day_note(&world, i);
                note.lines().any(|l| l.contains(&line) && l.contains("usually goes on credit"))
            });
    }
    assert!(named, "no member's note names the anchor's supply");

    // A share past everybody, or an anchor the town does not have, is refused.
    let mut bad = cfg.clone();
    bad.model.model = "m".into();
    bad.social.anchor_ppm = 1_000_001;
    assert!(bad.check().is_err());
    bad.social.anchor_ppm = 500_000;
    assert!(bad.check().is_ok());
    bad.anchor = false;
    assert!(bad.check().is_err(), "a share of trade with no anchor to trade with");
}

/// **What the town's cash could not settle is what its buyers' cash could
/// not pay** (`world::Traded`, `shortfall`): a trade left off edet whose
/// buyer has the cash is paid and not short, one whose buyer has not is
/// short and did not go through (`Settled.paid`), and one recorded on edet
/// is short by the buyer's cash at that point of the settling, names the
/// offer that recorded it, and moves no cash. The readout counts exactly
/// that: a town whose households hold nothing cannot settle a single trade,
/// a town of the rich settles every one, the two readings of one town are
/// the same bytes, and the seated town admits the people with no account.
///
/// Mutations that bite: write `cash_short` as `false`, or as `paid`; count
/// the recorded trade as unrecorded; read `homes` off the anchor's purchases;
/// admit only members in `Days::Seated`.
#[test]
fn what_the_town_s_cash_could_not_settle_is_what_its_buyers_could_not_pay() {
    use edet_civitas::shortfall::{read, Days};
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![0]);
    // Member 0 sells 20.00 to person 7, buys 30.00 from person 8, and buys
    // 20.00 from member 1, the last recorded on edet.
    world.persons[0].money.sell_to = Some((7, 2_000));
    world.persons[0].money.buy_from = Some((8, 3_000));
    world.persons[0].money.town_sales = vec![(1, 2_000, None)];
    world.economy.purses[0].cash = 500;
    world.economy.purses[7].cash = 100_000;
    world.economy.purses[1].cash = 1_500;
    let errors = std::collections::BTreeMap::new();
    let mut day = Day::new(&world, &errors, 0, 1);
    let a = day.call("offer_sale", &json!({ "counterparty": "1", "you_are": "buyer", "amount": "20.00", "days": 30 }));
    assert!(!a.is_error, "{}", a.text);
    let seen = world.seen_of(0);
    let results = world.run_day(1, 0, &day.acts, seen);
    let digest = match results.as_slice() {
        [edet_civitas::acts::ActResult::Opened { digest }] => digest.clone(),
        other => panic!("{other:?}"),
    };
    let t = |seller: usize, buyer: usize| {
        world
            .traded
            .iter()
            .find(|t| t.seller == seller && t.buyer == buyer)
            .unwrap_or_else(|| panic!("{:?}", world.traded))
    };
    let (from_8, to_7, from_1) = (t(8, 0), t(0, 7), t(1, 0));
    // The sale settles first, and paid 20.00 for it member 0 holds 25.00:
    // the purchase of 30.00 does not go through.
    assert!(!from_8.recorded && from_8.cash_short, "{from_8:?}");
    assert!(!to_7.recorded && !to_7.cash_short, "the customer had the cash: {to_7:?}");
    // Holding 25.00 when the recorded purchase comes to be settled, it would
    // have paid it.
    assert!(from_1.recorded && from_1.refs == vec![digest] && from_1.contracts.is_empty(), "{from_1:?}");
    assert!(!from_1.cash_short, "{from_1:?}");
    assert_eq!(world.traded.len(), 3);
    assert_eq!(world.settled.len(), 2, "the recorded trade is settled by nobody");
    assert!(world.settled.iter().any(|s| s.seller == 8 && !s.paid), "{:?}", world.settled);
    assert_eq!(world.economy.purses[1].cash, 1_500, "nothing moved for the recorded trade");

    // Recorded on a purse short of it: short, and still nothing moves.
    world.open_tick(2, vec![0]);
    world.persons[0].money.sell_to = None;
    world.persons[0].money.buy_from = None;
    world.persons[0].money.town_sales = vec![(1, 2_000, None)];
    world.economy.purses[0].cash = 100;
    let mut day = Day::new(&world, &errors, 0, 2);
    let a = day.call("offer_sale", &json!({ "counterparty": "1", "you_are": "buyer", "amount": "20.00", "days": 30 }));
    assert!(!a.is_error, "{}", a.text);
    let seen = world.seen_of(0);
    world.run_day(2, 0, &day.acts, seen);
    assert!(matches!(world.traded.as_slice(), [t] if t.cash_short && t.recorded), "{:?}", world.traded);
    assert!(world.settled.is_empty() && world.economy.purses[0].cash == 100);

    // Every household holding nothing and earning nothing.
    let mut poor = cfg.clone();
    poor.households = cards
        .iter()
        .map(|c| (c.name.clone(), edet_civitas::config::Household { wealth_pct: 0, ..Default::default() }))
        .collect();
    poor.economy.wealth_min_months_of_bills_ppm = 0;
    poor.economy.income_monthly_minor = 0;
    poor.economy.bills_monthly_minor = 0;
    let r = read(&poor, 40, Days::Scheduled).expect("the readout");
    assert!(r.all.trades > 50, "{:?}", r.all);
    assert_eq!(r.all.short, r.all.trades, "a town holding nothing settles nothing: {:?}", r.all);
    let mut rich = cfg.clone();
    rich.households.clear();
    rich.economy.wealth_base_minor = 4_000_000_000;
    let r = read(&rich, 40, Days::Scheduled).expect("the readout");
    assert!(r.all.trades > 50 && r.all.short == 0, "{:?}", r.all);
    assert_eq!(r.homes.trades + r.anchor_buying.trades, r.all.trades);
    assert!(r.homes_from_anchor.trades <= r.homes.trades);

    let once = read(&cfg, 40, Days::Scheduled).expect("the readout").text();
    assert_eq!(once, read(&cfg, 40, Days::Scheduled).expect("the readout").text(), "one town, two readings");
    assert!(once.contains("cash could not settle: "), "{once}");
    let seated = read(&cfg, 40, Days::Seated).expect("the readout");
    let scheduled = read(&cfg, 40, Days::Scheduled).expect("the readout");
    assert!(seated.lived > scheduled.lived, "{} against {}", seated.lived, scheduled.lived);
}

/// **A founder is told how a seed stands behind people where the town asks
/// for it** (`RunConfig::founding_practice`, `doc/runbook.md` step 0), on its
/// first day only and as facts of the ledger: that a seed stands behind
/// nobody until its member puts it there, the four ways a stake is written,
/// and what its own seed reaches through any one member — φ of that
/// founder's seed, the anchor's its own. No practice and no agreement: it is
/// told of no customers it named, nor of founders listing the anchor among
/// the beneficiaries of their sales. Nobody but a founder is told it, and off
/// it is told to nobody.
///
/// Mutations that bite: push it whatever the switch says; never push it;
/// reach it off `founder_seed_minor` rather than the member's own seed; say
/// the founders named customers or agreed to list the anchor.
#[test]
fn a_founder_is_told_how_a_seed_stands_behind_people_where_the_town_asks_for_it() {
    use edet_civitas::prompt::{day_note, SEED_STANDS_BEHIND};
    use edet_civitas::world::{genesis, World};

    let mut cfg = config();
    cfg.founding_practice = true;
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, Vec::new());
    let phi = world.st().params.stake_fraction_bounded();
    assert_eq!(phi, 0.5, "the note says half");
    for p in world.persons.iter().filter(|p| p.member.is_some()) {
        let note = day_note(&world, p.index);
        let seed = world.st().seed_members.get(&p.member.unwrap_or(u64::MAX)).copied().unwrap_or(0);
        match p.founder {
            true => {
                assert!(note.contains(SEED_STANDS_BEHIND), "founder {}: {note}", p.index);
                let reach = format!(
                    "What your seed reaches through any one member is at most {}, half of it.\n",
                    edet_civitas::fmt_minor(seed / 2)
                );
                assert!(note.contains(&reach), "founder {}: {note}", p.index);
                for practice in
                    ["named the customers", "agreed", "beneficiaries of their sales", "beneficiaries of its sales"]
                {
                    assert!(!note.contains(practice), "founder {} told {practice:?}: {note}", p.index);
                }
            }
            false => assert!(!note.contains(SEED_STANDS_BEHIND), "member {}: {note}", p.index),
        }
    }
    let anchor = world.persons.iter().position(|p| p.anchor).expect("the anchor is a founder");
    let reach = cfg.founder_seed_minor * cfg.anchor_seed_pct / 100 / 2;
    assert!(day_note(&world, anchor).contains(&format!("at most {}, half", edet_civitas::fmt_minor(reach))));
    // An own day lived: the next note is no first day's.
    world.persons[anchor].last_day = Some(1);
    world.persons[anchor].last_own_day = Some(1);
    world.persons[anchor].lived_own_day = true;
    assert!(!day_note(&world, anchor).contains(SEED_STANDS_BEHIND), "told again on a later day");

    cfg.founding_practice = false;
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, Vec::new());
    for p in &world.persons {
        assert!(!day_note(&world, p.index).contains(SEED_STANDS_BEHIND), "off, told to {}", p.index);
    }
}

/// **A card may be given a day on every tick, out of the same budget**
/// (`CardSessions::every_tick`): its person has one of every tick's days the
/// rule would admit it to, the day holds as many days as the rule gives
/// whatever the card, so the budget counts it, the others' days are the
/// rule's next ones, and the day is lived in the rule's order. Under the
/// town's rule the same anchor misses most ticks, and a card nobody plays
/// moves nothing.
///
/// Mutations that bite: drop the every-tick preference from
/// `schedule::today_among` (the anchor misses ticks); give its day on top of
/// the rule's (`room` as `n`: a day too many); drop the day's re-sort (the
/// anchor is lived before people who had no day yesterday).
#[test]
fn a_card_given_every_tick_has_a_day_on_every_tick_out_of_the_same_budget() {
    use edet_civitas::config::CardSessions;
    use edet_civitas::world::{genesis, schedule, World};

    let mut cfg = config();
    cfg.population = 30;
    cfg.adopters_at_genesis = Some(24);
    cfg.turn_budget = 300;
    cfg.target_ticks = 40;
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let found = |c: &RunConfig| World::found(c, &genesis(c, &cards)).expect("the town is founded");
    let anchor = found(&cfg).persons.iter().position(|p| p.anchor).expect("an anchor");
    let daily = CardSessions { every_tick: true, ..Default::default() };
    let mut with = cfg.clone();
    with.sessions_by_card
        .insert(found(&cfg).persons[anchor].card_name.clone(), daily.clone());
    let mut nobody = cfg.clone();
    nobody.sessions_by_card.insert("a card nobody plays".into(), daily);
    let live = |w: &mut World, tick: u64, today: &[usize]| {
        w.open_tick(tick, today.to_vec());
        for &p in today {
            let seen = w.seen_of(p);
            w.run_day(tick, p, &[], seen);
        }
        w.close_tick();
    };
    let (mut plain, mut counter, mut other) = (found(&cfg), found(&with), found(&nobody));
    let mut missed = 0;
    for tick in 1..=cfg.target_ticks {
        let rule = schedule::today(&plain, tick);
        assert_eq!(schedule::today(&other, tick), rule, "a card nobody plays moved day {tick}");
        missed += u64::from(!rule.contains(&anchor));
        let today = schedule::today(&counter, tick);
        // The same world read under the town's rule.
        let mut as_rule = counter.clone();
        as_rule.cfg = cfg.clone();
        let theirs = schedule::today(&as_rule, tick);
        assert_eq!(today.len(), theirs.len(), "day {tick}: the anchor's day is not one of the day's days");
        assert!(today.contains(&anchor), "day {tick}: no day for the anchor: {today:?}");
        let others: Vec<usize> = today.iter().copied().filter(|&p| p != anchor).collect();
        let next: Vec<usize> = theirs.iter().copied().filter(|&p| p != anchor).take(others.len()).collect();
        assert_eq!(others, next, "day {tick}: the others' days are not the rule's");
        // The rule's order: who comes after the anchor, which had a day
        // yesterday, had one too.
        if tick > 1 {
            let at = today.iter().position(|&p| p == anchor).expect("the anchor's day");
            assert!(
                today[at + 1..]
                    .iter()
                    .all(|&p| counter.persons[p].last_own_day == Some(tick - 1)),
                "day {tick}: the anchor is lived out of the rule's order: {today:?}"
            );
        }
        live(&mut plain, tick, &rule);
        live(&mut other, tick, &rule);
        live(&mut counter, tick, &today);
    }
    assert!(missed > cfg.target_ticks / 2, "under the town's rule the anchor missed only {missed} ticks");
    assert_eq!(counter.turns_used, plain.turns_used, "the budget counts the anchor's days as any");
}

/// **A card may be given its own number of calls a session**
/// (`CardSessions::max_calls_per_turn`), its scheduled day's and its notified
/// session's alike: a person who never ends its day has that many calls
/// answered, and one more told the day is over; everybody else the town's.
///
/// Mutation that bites: read `model.max_calls_per_turn` in `session::live_day`
/// whatever the card (the anchor's day ends at the town's 8).
#[test]
fn a_card_given_its_own_calls_has_that_many_a_session() {
    use edet_civitas::config::CardSessions;
    use edet_civitas::event::Usage;
    use edet_civitas::model::{CallError, Request, Response};
    use edet_civitas::session::{live_day, Outcome};
    use edet_civitas::world::{genesis, World};

    /// A person who looks at their account and never ends the day.
    struct Restless;
    impl Model for Restless {
        fn call(&mut self, req: &Request) -> Result<Response, CallError> {
            Ok(Response {
                content: vec![serde_json::json!({
                    "type": "tool_use", "id": format!("toolu_{}", req.messages.len()), "name": "my_account", "input": {}
                })],
                stop_reason: "tool_use".into(),
                usage: Usage { calls: 1, ..Default::default() },
                reasoning: None,
            })
        }
        fn name(&self) -> String {
            "restless".into()
        }
    }

    let mut cfg = config();
    cfg.model.max_calls_per_turn = 8;
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let anchor = edet_civitas::config::anchor_card(&cfg, &cards)
        .expect("an anchor card")
        .name
        .clone();
    cfg.sessions_by_card
        .insert(anchor, CardSessions { max_calls_per_turn: Some(30), ..Default::default() });
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, Vec::new());
    let k = edet_civitas::prompt::Knowledge::load(&cfg).expect("the knowledge loads");
    let anchor = world.persons.iter().position(|p| p.anchor).expect("the anchor");
    let member = world
        .persons
        .iter()
        .position(|p| p.member.is_some() && !p.anchor)
        .expect("a member");
    for notified in [false, true] {
        for (person, calls) in [(anchor, 30usize), (member, 8)] {
            let Outcome::Lived { messages, usage, .. } =
                live_day(&mut Restless, &cfg, &k, &world, &[], person, 1, notified)
            else {
                panic!("person {person}'s day was a silence")
            };
            assert_eq!(usage.calls, calls as u64 + 1, "person {person}, notified {notified}");
            let answers: Vec<&str> = messages
                .iter()
                .flat_map(|m| m["content"].as_array().into_iter().flatten())
                .filter(|b| b["type"] == "tool_result")
                .map(|b| b["content"].as_str().unwrap_or_default())
                .collect();
            assert_eq!(answers.len(), calls + 1, "person {person}, notified {notified}");
            assert!(answers[..calls].iter().all(|a| *a != edet_civitas::tools::DAY_OVER), "person {person}");
            assert_eq!(answers[calls], edet_civitas::tools::DAY_OVER, "person {person}");
        }
    }
}

/// **The readout's anchor load and a term's ask are what the lived days
/// carried** (`shortfall`): its figures day by day and tick by tick add up to
/// its totals; a town where everybody holds an account asks the anchor to
/// sign the sales its own note carries while their sellers have none; the
/// anchor's sessions are its card's; and the homes' purchases cash could not
/// settle are said by term in units, beside the seed the founders declare.
///
/// Mutations that bite: leave the carried sales out of `signs_if_seated`
/// (seated, it asks no more than members' notes do); read the anchor's calls
/// off the town and not its card; take the seed off `founder_seed_minor`;
/// drop a term's value from the line.
#[test]
fn the_readout_says_the_anchor_s_load_day_by_day_and_a_term_s_ask_beside_the_seed() {
    use edet_civitas::config::CardSessions;
    use edet_civitas::fmt_minor;
    use edet_civitas::shortfall::{read, Days};

    let mut cfg = config();
    cfg.population = 30;
    cfg.adopters_at_genesis = Some(8);
    cfg.turn_budget = 300;
    cfg.target_ticks = 40;
    cfg.social.anchor_ppm = 600_000;
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let card = edet_civitas::config::anchor_card(&cfg, &cards)
        .expect("an anchor card")
        .name
        .clone();
    cfg.sessions_by_card
        .insert(card, CardSessions { every_tick: true, max_calls_per_turn: Some(30), ..Default::default() });
    let seed = cfg.founder_seed_minor * (cfg.founders as u64 - 1) + cfg.founder_seed_minor * cfg.anchor_seed_pct / 100;
    for days in [Days::Scheduled, Days::Seated] {
        let r = read(&cfg, 40, days).expect("the readout");
        let a = &r.anchor;
        assert_eq!((a.days, a.calls, a.every_tick), (40, 30, true), "{days:?}");
        assert_eq!((a.opens.len() as u64, a.opens.iter().sum::<u64>()), (a.days, a.on_its_note), "{days:?}");
        assert_eq!((a.signs.len() as u64, a.signs.iter().sum::<u64>()), (r.ticks, a.to_sign), "{days:?}");
        assert_eq!(a.signs_if_seated.len() as u64, r.ticks);
        assert!(a.signs_if_seated.iter().sum::<u64>() >= a.to_sign_if_members, "{days:?}");
        if days == Days::Seated {
            assert!(
                a.signs_if_seated.iter().sum::<u64>() > a.to_sign_if_members,
                "the sales to the anchor its own note carries are asked of nobody"
            );
        }
        assert_eq!(r.seed, seed, "{days:?}");
        assert_eq!(r.homes_by_term.iter().map(|s| s.short_value).sum::<u64>(), r.homes.short_value);
        let text = r.text();
        assert!(text.contains("; 30 call(s) a session"), "{text}");
        let line = text
            .lines()
            .find(|l| l.trim_start().starts_with("by term, in units: "))
            .unwrap_or_else(|| panic!("{text}"));
        let terms: Vec<String> = r
            .homes_by_term
            .iter()
            .enumerate()
            .map(|(i, s)| format!("days {}-{} {}", i * 30 + 1, ((i + 1) * 30).min(40), fmt_minor(s.short_value)))
            .collect();
        assert!(line.ends_with(&format!("{}; the seed declared {}", terms.join("; "), fmt_minor(seed))), "{line}");
    }
    // The town's rule: its calls, and in the seated town not every tick.
    cfg.sessions_by_card.clear();
    let r = read(&cfg, 40, Days::Seated).expect("the readout");
    assert_eq!((r.anchor.calls, r.anchor.every_tick), (cfg.model.max_calls_per_turn, false));
    assert!(r.anchor.days < 40, "{} days", r.anchor.days);
}

/// **A notified session settles none of the day's trades and spends none of
/// its money** (`World::own_day`): its note lists the requests that arrived
/// and nothing else, so what the person was never shown stays for their next
/// scheduled day, whose note carries it, and is settled there, once. Nor is
/// the session's hand payment refused for a trade it never showed, to a
/// supplier or to the buyer that carries the person's sale, and "new" is not
/// refused for a partner it never named.
///
/// Mutations that bite: settle in every session (`settle` without
/// `own_day`: the unseen trades are paid at the notified session); spend the
/// money in every session (the trades and the income are gone by the own
/// day); read the day's trades in the `TRADE_SETTLES` guard or the "new"
/// check, or the carried sale in the `TRADE_CARRIED` guard, whatever the
/// session (the hand payments and "new" refused); read `own_day` after the
/// day is spent (the own day settles nothing).
#[test]
fn a_notified_session_settles_nothing_of_the_day_s_trades_and_its_own_day_does() {
    use edet_civitas::acts::{Act, ActResult};
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use serde_json::json;

    let mut cfg = config();
    // No draw replaces what the test puts on the notes.
    cfg.economy.buys_ppm = 0;
    cfg.economy.sells_ppm = 0;
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![0]);
    let member = world
        .persons
        .iter()
        .position(|p| p.member.is_some() && p.index != 0)
        .expect("a member");
    let mut outside = world.persons.iter().filter(|p| p.member.is_none()).map(|p| p.index);
    let (supplier, seller) = (outside.next().expect("an outsider"), outside.next().expect("another"));
    // The member's note would carry a purchase from the supplier and the
    // seller's sale to it; the seller's own note says the member records it.
    let m = &mut world.persons[member].money;
    m.buy_from = Some((supplier, 3_000));
    m.sell_to = None;
    m.town_sales = vec![(seller, 2_000, None)];
    m.income = 5_000;
    world.persons[seller].money.sell_to = Some((member, 2_000));
    world.persons[seller].money.sell_carried = true;
    for i in [member, supplier, seller] {
        world.economy.purses[i].cash = 100_000;
    }
    assert!(!world.own_day(1, member) && !world.own_day(1, seller), "neither is on the day's schedule");

    // Notified, the member is told of no trade, and "new" is no partner's.
    let errors = std::collections::BTreeMap::new();
    let mut day = Day::new(&world, &errors, member, 1);
    let new =
        day.call("offer_sale", &json!({ "counterparty": "new", "you_are": "seller", "amount": "20.00", "days": 30 }));
    assert!(!new.text.contains("Your trade today is with"), "{}", new.text);
    let pay = |to: usize| vec![Act::PayCash { to, amount_minor: 1_000, note: String::new() }];
    let seen = world.seen_of(member);
    let paid = world.run_day(1, member, &pay(supplier), seen);
    assert!(matches!(paid.as_slice(), [ActResult::Paid]), "{paid:?}");
    let seen = world.seen_of(seller);
    let paid = world.run_day(1, seller, &pay(member), seen);
    assert!(matches!(paid.as_slice(), [ActResult::Paid]), "{paid:?}");
    assert!(world.settled.is_empty() && world.traded.is_empty(), "{:?}", world.settled);
    let cash = |w: &World, i: usize| w.economy.purses[i].cash;
    assert_eq!((cash(&world, supplier), cash(&world, member)), (101_000, 100_000), "the two hand payments alone");
    let kept = &world.persons[member].money;
    assert_eq!((kept.buy_from, kept.income), (Some((supplier, 3_000)), 5_000), "spent by a notified session");
    assert_eq!(kept.town_sales, vec![(seller, 2_000, None)]);

    // The member's own day: its note carries them, and its end settles them.
    world.open_tick(2, vec![member]);
    assert!(world.own_day(2, member));
    let income = world.persons[member].money.income;
    assert!(income >= 5_000, "{income}");
    let note = day_note(&world, member);
    assert!(note.contains(&format!("income of {} arrived", edet_civitas::fmt_minor(income))), "{note}");
    assert!(note.contains(&format!("you need 30.00 of what {}", world.name_of(supplier))), "{note}");
    assert!(note.contains(&format!("you need 20.00 of what {}", world.name_of(seller))), "{note}");
    let seen = world.seen_of(member);
    world.run_day(2, member, &[], seen);
    let pairs: Vec<(usize, usize, u64, bool)> =
        world.settled.iter().map(|s| (s.buyer, s.seller, s.amount, s.paid)).collect();
    assert_eq!(pairs, vec![(member, supplier, 3_000, true), (member, seller, 2_000, true)]);
    assert_eq!(world.traded.len(), 2);
    assert_eq!(world.persons[member].money.income, 0, "spent by its own day");
    // A later session of the same tick is notified, and settles nothing more.
    let seen = world.seen_of(member);
    world.run_day(2, member, &[], seen);
    assert_eq!(world.settled.len(), 2, "a trade is settled once");
}

/// **A notified session spends none of the news, the square or the mail its
/// note never showed** (`World::own_day`): what arrived for a person after
/// their own day is in their next own day's note, though a notified session
/// came between, and that day spends it, once.
///
/// Mutations that bite: drain the news in every session (the line is gone by
/// the next note); mark the square and the mail read in every session (the
/// post and the message are).
#[test]
fn a_notified_session_spends_none_of_the_news_square_or_mail_it_never_showed() {
    use edet_civitas::prompt::notified_note;
    use edet_civitas::world::{genesis, Mail, Said, World};

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let member = world
        .persons
        .iter()
        .position(|p| p.member.is_some() && !p.founder)
        .expect("a member");
    let other = world.persons.iter().position(|p| p.index != member).expect("somebody else");
    world.open_tick(1, vec![member]);
    let seen = world.seen_of(member);
    world.run_day(1, member, &[], seen);
    // After its own day: a line of news, a post and a message for it.
    world.persons[member].news.push("A line of news for you".into());
    world.seq += 1;
    world
        .square
        .push(Said { seq: world.seq, tick: 1, person: other, text: "A word on the square".into() });
    world.seq += 1;
    world
        .mail
        .push(Mail { seq: world.seq, tick: 1, from: other, to: member, text: "A private word".into() });
    let told = notified_note(&world, member);
    for said in ["A line of news", "A word on the square", "A private word"] {
        assert!(!told.contains(said), "a notified note shows it: {told}");
    }
    assert!(!world.own_day(1, member), "a second session of the tick is notified");
    let seen = world.seen_of(member);
    world.run_day(1, member, &[], seen);

    world.open_tick(2, vec![member]);
    let note = day_note(&world, member);
    assert!(note.contains("- A line of news for you\n"), "the news: {note}");
    assert!(note.contains("\"A word on the square\""), "the post: {note}");
    assert!(note.contains(&format!("from {}: \"A private word\"", world.name_of(other))), "the message: {note}");
    let seen = world.seen_of(member);
    world.run_day(2, member, &[], seen);
    world.open_tick(3, vec![member]);
    let note = day_note(&world, member);
    for said in ["A line of news", "A word on the square", "A private word"] {
        assert!(!note.contains(said), "spent twice: {note}");
    }
}

/// **A first day is a person's first own day** (`Person::lived_own_day`): a
/// notified session before it shows none of the introduction, so the note of
/// the own day after it carries it, for somebody with no account and for a
/// member alike.
///
/// Mutation that bites: set `lived_own_day` on a notified session too (the
/// introduction is spent by it).
#[test]
fn a_first_day_s_introduction_waits_for_the_first_own_day() {
    use edet_civitas::world::{genesis, World};

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let outsider = world
        .persons
        .iter()
        .position(|p| p.member.is_none() && p.introduced_by.is_none() && p.joined_tick == 0)
        .expect("somebody of the town with no account");
    let member = world
        .persons
        .iter()
        .position(|p| p.member.is_some() && !p.founder)
        .expect("a member");
    world.open_tick(1, Vec::new());
    for p in [outsider, member] {
        let seen = world.seen_of(p);
        world.run_day(1, p, &[], seen);
        assert_eq!((world.persons[p].last_day, world.persons[p].last_own_day), (Some(1), None));
    }
    world.open_tick(2, vec![outsider, member]);
    let note = day_note(&world, outsider);
    assert!(note.contains("You set up a wallet on edet on day"), "{note}");
    let note = day_note(&world, member);
    assert!(note.contains("You have had a wallet on edet since day"), "{note}");
}

/// **A notified session is no day of the person's in the schedule**
/// (`Person::last_own_day`): the scheduler gives its days to whoever has
/// gone longest without one of their own, so who had a notified session the
/// day before moves nobody's turn.
///
/// Mutation that bites: count a person's days by `last_day` (the member
/// notified yesterday loses its turn today).
#[test]
fn a_notified_session_is_no_day_of_the_person_s_in_the_schedule() {
    use edet_civitas::world::{genesis, schedule, World};

    let mut cfg = config();
    cfg.population = 30;
    cfg.adopters_at_genesis = Some(24);
    cfg.turn_budget = 300;
    cfg.target_ticks = 40;
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let found = || World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    // Day 1 lived, and one member who had no day of its own notified.
    let day_one = |notified: usize| {
        let mut w = found();
        let today = schedule::today(&w, 1);
        w.open_tick(1, today.clone());
        for p in today.iter().copied().chain([notified]) {
            let seen = w.seen_of(p);
            w.run_day(1, p, &[], seen);
        }
        w.close_tick();
        (w, today)
    };
    let first = schedule::today(&found(), 1);
    let unscheduled =
        |w: &World, p: usize| w.persons[p].member.is_some() && !first.contains(&p) && !w.persons[p].anchor;
    let w0 = found();
    let x = (0..w0.persons.len())
        .find(|&p| unscheduled(&w0, p))
        .expect("a member with no day on day 1");
    let (a, today) = day_one(x);
    assert_eq!(today, first);
    let two = schedule::today(&a, 2);
    let m = two
        .iter()
        .copied()
        .find(|&p| p != x && unscheduled(&a, p))
        .expect("somebody with no day of their own has one on day 2");
    let (b, _) = day_one(m);
    assert_eq!(b.persons[m].last_day, Some(1));
    assert_eq!(schedule::today(&b, 2), two, "a notified session moved the schedule");
}

/// **A silent own day spends no introduction.** A member whose first own day
/// was silent (the call failed) was shown nothing, though the day took its
/// turn in the schedule (`Person::last_own_day`): the next own day it lives
/// is its first, and carries the introduction; the one after does not.
///
/// Mutation that bites: tell a first day by `last_own_day` again (the silent
/// day spends the introduction).
#[test]
fn a_silent_first_own_day_spends_no_introduction() {
    use edet_civitas::world::{genesis, World};

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let member = world
        .persons
        .iter()
        .position(|p| p.member.is_some() && !p.founder)
        .expect("a member");
    world.open_tick(1, vec![member]);
    world.silent_day(1, member, "the call failed");
    assert_eq!(world.persons[member].last_own_day, Some(1), "the silent day took its turn");
    world.open_tick(2, vec![member]);
    let note = day_note(&world, member);
    assert!(note.contains("This is your first day with a wallet on edet."), "{note}");
    let seen = world.seen_of(member);
    world.run_day(2, member, &[], seen);
    world.open_tick(3, vec![member]);
    let note = day_note(&world, member);
    assert!(!note.contains("first day with a wallet"), "told twice: {note}");
}

/// **A first day after a notified session names the day the wallet was set
/// up.** A notified session on day one showed only its requests, so the
/// introduction waits for the own day after it; but the wallet was set up on
/// day one, and "You have never used edet. You have set up a wallet today"
/// would be false there. With no session before it, the words are as they were.
///
/// Mutation that bites: ignore `wallet_since` (the outsider is told it set
/// its wallet up today, a day after it did).
#[test]
fn a_first_day_after_a_notified_session_names_the_day_the_wallet_was_set_up() {
    use edet_civitas::world::{genesis, World};

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let outsider = world
        .persons
        .iter()
        .position(|p| p.member.is_none() && p.introduced_by.is_none() && p.joined_tick == 0)
        .expect("somebody of the town with no account");
    let member = world
        .persons
        .iter()
        .position(|p| p.member.is_some() && !p.founder)
        .expect("a member");
    let first = world.open_tick(1, Vec::new());
    for p in [outsider, member] {
        let seen = world.seen_of(p);
        world.run_day(1, p, &[], seen);
    }
    world.open_tick(2, vec![outsider, member]);
    let note = day_note(&world, outsider);
    assert!(note.contains(&format!("You set up a wallet on edet on day {first}, ")), "{note}");
    assert!(!note.contains("You have never used edet.") && !note.contains("a wallet today"), "{note}");
    let note = day_note(&world, member);
    assert!(note.contains(&format!("You have had a wallet on edet since day {first}.")), "{note}");
    assert!(note.contains("Your account is open and holds nothing yet."), "{note}");

    // No session before it: a first day says so.
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![outsider, member]);
    let note = day_note(&world, outsider);
    assert!(note.contains("You have never used edet. You have set up a wallet today"), "{note}");
    let note = day_note(&world, member);
    assert!(note.contains("This is your first day with a wallet on edet."), "{note}");
}

/// **A run's rates are bound to the model and tier they were read for, and
/// every dollar figure says them**: a price read for another model, another
/// tier or no model is refused at the start and on a resume under another
/// model until it is given again; the day line, the ending at the cap, the
/// resume's bill and the tape's cost table each name the rates and the model
/// and tier; the manifest records them; the table prices a tape at its own
/// rates where none are given, and shows the largest single call's prompt.
///
/// Mutations that bite: drop `Price::binds` from `RunConfig::check` (another
/// model's rates are taken); drop the rates from `Runner::bill` (the day line
/// names none); sum the largest call in `Usage::add` instead of taking the
/// larger.
#[test]
fn a_price_is_bound_to_its_model_and_tier_and_every_bill_says_its_rates() {
    use edet_civitas::config::Price;
    use edet_civitas::event::{Event, Usage};
    use edet_civitas::model::{CallError, Request, Response};
    use serde_json::json;

    /// The scripted person, counted as an endpoint would count it: a prompt
    /// that grows with the day.
    struct Counted(Scripted);
    impl Model for Counted {
        fn call(&mut self, req: &Request) -> Result<Response, CallError> {
            let mut r = self.0.call(req)?;
            r.usage = Usage::call(100_000 * req.messages.len() as u64, 1_000, 50_000, 0);
            Ok(r)
        }
        fn name(&self) -> String {
            "counted".into()
        }
    }

    let mut cfg = config();
    cfg.concurrency = 0;
    cfg.model.model = "model-a".into();
    cfg.model.extra_body.insert("service_tier".into(), json!("flex"));
    let rates = Price::parse("0.10,0.60,0.01,0.125").expect("four rates");
    let bound = rates.clone().for_run(&cfg.model);
    assert_eq!((bound.model.as_str(), bound.service_tier.as_deref()), ("model-a", Some("flex")));
    for wrong in [
        Price { model: "model-b".into(), ..bound.clone() },
        Price { service_tier: None, ..bound.clone() },
        rates.clone(),
    ] {
        cfg.model.price = Some(wrong.clone());
        let refused = cfg.check().expect_err("rates read for another model or tier");
        assert!(refused.contains("model-a, flex tier") && refused.contains("give them again"), "{refused}");
    }
    cfg.model.price = Some(bound.clone());
    cfg.check().expect("rates read for the run's model and tier");
    cfg.cap_dollars = 3.0;

    let dir = std::env::temp_dir().join(format!("edet-civitas-priced-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut model = Counted(Scripted);
    let mut runner = Runner::start(cfg.clone(), &dir, model.name()).expect("a run starts");
    let mut lines = Vec::new();
    runner
        .live(&mut model, &Options { api_key_file: None, days: None }, &mut |l: &str| lines.push(l.to_string()))
        .expect("the run lives to its cap");
    let said = bound.rates();
    assert!(said.contains("$0.10 in, $0.01 cached, $0.125 cache write, $0.60 out") && said.contains("model-a, flex"));
    let days: Vec<&String> = lines.iter().filter(|l| l.starts_with("day ")).collect();
    assert!(!days.is_empty() && days.iter().all(|l| l.contains(&said)), "{days:?}");
    let ended = runner.world.ended.clone().expect("the cap ended it");
    assert!(ended.starts_with("the cap of $3.00 is reached") && ended.ends_with(&said), "{ended}");
    assert!(runner.bill().ends_with(&said), "{}", runner.bill());

    // The tape records the rates with the model and tier, and prices itself
    // at them.
    let manifest = edet_civitas::tape::read_manifest(&dir).expect("the manifest");
    assert_eq!(manifest.config.model.price.as_ref(), Some(&bound));
    let (_, r) = replay(&dir, None).expect("the tape replays");
    let table = edet_civitas::run::cost_table(&r.events, r.lives.len(), manifest.config.model.price.as_ref(), "own");
    assert!(table.contains(&format!("{said}, own")), "{table}");
    let mut largest = Usage::default();
    for e in &r.events {
        if let Event::Day { usage, .. } | Event::Silent { usage, .. } = e {
            assert!(usage.largest_call_input_tokens <= usage.input_tokens + usage.cache_read_input_tokens);
            largest.add(usage);
        }
    }
    assert!(largest.largest_call_input_tokens > 0, "{largest:?}");
    let row = table
        .lines()
        .find(|l| l.contains("largest call's input"))
        .unwrap_or_else(|| panic!("{table}"));
    assert!(row.contains(&largest.largest_call_input_tokens.to_string()), "{row}");
    let mut two = Usage::call(5, 0, 2, 0);
    two.add(&Usage::call(4, 0, 0, 0));
    assert_eq!((two.calls, two.largest_call_input_tokens), (2, 7), "the larger call, not the sum");

    // A resume under another model is refused until its rates are given.
    let mut again = Runner::resume(&dir, "counted", false).expect("a run ended on its cap resumes");
    again.cfg.model.model = "model-c".into();
    let refused = again.cfg.check().expect_err("the tape's rates are model-a's");
    assert!(refused.contains("model-a, flex tier") && refused.contains("model-c, flex tier"), "{refused}");
    again.cfg.model.price = Some(rates.for_run(&again.cfg.model));
    again.cfg.check().expect("given again for the model it calls");
    std::fs::remove_dir_all(&dir).ok();
}

/// **What the model said of its reasoning is kept on the tape, beside the
/// conversation and never in it** (`tape::Exchange::reasoning`): every
/// reply's summary is on its exchange, at that reply's place, no call is ever
/// sent one, and the lives a replay rebuilds hold none. An exchange with none
/// is written as before, and a frame written before the field reads as none.
///
/// Mutations that bite: drop the summaries in `Runner::apply_day`; record a
/// summary at the place after its reply; put the summary in the reply's
/// content; write an empty field; refuse a frame without one.
#[test]
fn a_reasoning_summary_is_kept_on_the_tape_and_never_sent() {
    use edet_civitas::model::{CallError, Request, Response};
    use edet_civitas::tape::{read_exchanges, Exchange, ExchangeKind};

    /// The scripted person, with a summary of its reasoning on every reply;
    /// it fails the call if any summary comes back to it.
    struct Thinking(Scripted, u64);
    impl Model for Thinking {
        fn call(&mut self, req: &Request) -> Result<Response, CallError> {
            let sent = serde_json::to_string(req.messages).unwrap_or_default();
            if sent.contains("I thought ") {
                return Err(CallError::Failed(format!("a summary was sent back: {sent}")));
            }
            let mut r = self.0.call(req)?;
            self.1 += 1;
            r.reasoning = Some(format!("I thought {}", self.1));
            Ok(r)
        }
        fn name(&self) -> String {
            "thinking".into()
        }
    }

    let mut cfg = config();
    cfg.concurrency = 0;
    let dir = std::env::temp_dir().join(format!("edet-civitas-thinking-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut model = Thinking(Scripted, 0);
    let mut runner = Runner::start(cfg, &dir, model.name()).expect("a run starts");
    runner
        .live(&mut model, &Options { api_key_file: None, days: Some(6) }, &mut |_: &str| {})
        .expect("the days are lived");
    assert!(model.1 > 0, "the model was called");
    let days: Vec<Exchange> = read_exchanges(&dir)
        .expect("the exchanges")
        .into_iter()
        .filter(|x| x.what == ExchangeKind::Day)
        .collect();
    assert!(!days.is_empty());
    let mut kept = 0;
    for x in &days {
        let replies: Vec<usize> = (0..x.messages.len())
            .filter(|&i| x.messages[i]["role"] == "assistant")
            .collect();
        let at: Vec<usize> = x.reasoning.iter().map(|r| r.at).collect();
        assert_eq!(at, replies, "a summary at each reply's place: {:?}", x.reasoning);
        assert!(x.reasoning.iter().all(|r| r.summary.starts_with("I thought ")));
        assert!(!serde_json::to_string(&x.messages).unwrap().contains("I thought "), "{:?}", x.messages);
        kept += x.reasoning.len();
    }
    assert_eq!(kept as u64, model.1, "every summary is on the tape");
    let (_, r) = replay(&dir, None).expect("the tape replays");
    assert!(!serde_json::to_string(&r.lives).unwrap().contains("I thought "), "no life holds one");

    let plain = Exchange { reasoning: Vec::new(), ..days[0].clone() };
    let written = serde_json::to_value(&plain).expect("written");
    assert!(written.get("reasoning").is_none(), "{written}");
    let before: Exchange = serde_json::from_value(written).expect("a frame without the field reads");
    assert!(before.reasoning.is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

/// **The town draws `person` one trade today**, with `other`, of `amount`,
/// `person` selling where `sells`, and nothing else on its note; and the day
/// is its own. A sale on edet records a trade of the day where the town
/// settles them (`Day::act`), so a test that offers one draws it first.
fn draw(world: &mut edet_civitas::world::World, person: usize, other: usize, sells: bool, amount: u64) {
    if !world.schedule.contains(&person) {
        world.schedule.push(person);
    }
    world.persons[person].last_day = None;
    let m = &mut world.persons[person].money;
    (m.buy_from, m.sell_to, m.buy_or, m.town_bill_due) = (None, None, None, None);
    m.town_sales.clear();
    m.restocks.clear();
    m.sell_carried = false;
    match sells {
        true => m.sell_to = Some((other, amount)),
        false => m.buy_from = Some((other, amount)),
    }
}

/// The amount an offer's input names, in minor units.
fn offered(offer: &serde_json::Value) -> u64 {
    edet_civitas::parse_amount(offer["amount"].as_str().expect("an amount")).expect("an amount")
}

/// A sale on edet between two people, as their wallets make it: the opener's
/// day draws it (`draw`), the opener offers it, the other signs it, and each
/// day is applied. The signer's results.
fn trade(
    world: &mut edet_civitas::world::World,
    tick: u64,
    opener: usize,
    signer: usize,
    offer: serde_json::Value,
) -> Vec<edet_civitas::acts::ActResult> {
    use edet_civitas::tools::Day;
    let errors = std::collections::BTreeMap::new();
    draw(world, opener, signer, offer["you_are"] == "seller", offered(&offer));
    let mut day = Day::new(world, &errors, opener, tick);
    let a = day.call("offer_sale", &offer);
    assert!(!a.is_error, "{}", a.text);
    let acts = day.acts.clone();
    let seen = world.seen_of(opener);
    world.run_day(tick, opener, &acts, seen);
    let mut day = Day::new(world, &errors, signer, tick);
    let offers: serde_json::Value =
        serde_json::from_str(&day.call("offers", &serde_json::json!({})).text).expect("a view");
    let reference = offers["awaiting_me"][0]["ref"].as_str().expect("the offer waits").to_string();
    let s = day.call("sign_offer", &serde_json::json!({ "ref": reference }));
    assert!(!s.is_error, "{}", s.text);
    let acts = day.acts.clone();
    let seen = world.seen_of(signer);
    world.run_day(tick, signer, &acts, seen)
}

/// **How a sale was paid is read off the ledger at its own transition**: what
/// netted the seller's IOUs to the buyer, what the buyer's balance paid, what
/// the community covered and the IOU, the row as it was booked and not as the
/// day's close finds it, and the index writes the four. A newcomer's first
/// purchase is covered on the standing of the member that seated it and the
/// rest left an IOU; its seller buys back the same day, netting that IOU,
/// paying from the balance the cover gave it, and owing the rest. At the close
/// the first row reads covered whole, which is what the index could say of it.
///
/// Mutations that bite: take the balance as the seller's whole tally (the
/// row's part counted twice); read the netting as nothing; read the cover as
/// the whole row.
#[test]
fn how_a_sale_was_paid_is_read_off_the_ledger_at_its_transition() {
    use edet_civitas::acts::ActResult;
    use edet_civitas::world::{genesis, World};
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, Vec::new());
    let founder = world.persons.iter().position(|p| p.founder && !p.anchor).expect("a founder");
    // Another founder sells to it, whose standing bonds an IOU.
    let seller = world
        .persons
        .iter()
        .position(|p| p.founder && !p.anchor && p.index != founder)
        .expect("a second founder");
    let outsider = world.persons.iter().position(|p| p.member.is_none()).expect("an outsider");
    let address = world.persons[outsider].address();
    let applied = |r: &[ActResult]| match r {
        [ActResult::Applied { tx_id, contract, .. }] => (tx_id.clone(), *contract),
        other => panic!("not applied: {other:?}"),
    };

    // The founder buys from the outsider and seats it, standing behind its
    // first purchase up to what it paid.
    let r = trade(
        &mut world,
        1,
        founder,
        outsider,
        json!({ "counterparty": address, "you_are": "buyer", "amount": "40.00", "days": 30 }),
    );
    applied(&r);
    let n = world.persons[outsider].member.expect("seated");
    let sid = world.persons[seller].member.expect("a member");

    // Its first purchase: covered on the founder's standing, the rest an IOU.
    let r = trade(
        &mut world,
        1,
        seller,
        outsider,
        json!({ "counterparty": n.to_string(), "you_are": "seller", "amount": "100.00", "days": 30 }),
    );
    let (first_tx, first_row) = applied(&r);
    let first_row = first_row.expect("a row");
    let first = world
        .sales
        .iter()
        .find(|s| s.tx_id == first_tx)
        .expect("the sale is recorded")
        .clone();
    let row = &world.st().contracts[&first_row];
    assert_eq!((first.seller, first.buyer, first.amount), (seller, outsider, 10_000));
    assert_eq!((first.netted, first.balance), (0, 0), "{first:?}");
    assert_eq!((first.covered, first.iou), (4_000, 6_000), "{first:?}");
    assert_eq!((row.original - row.uncovered, row.uncovered), (first.covered, first.iou), "the row as booked");
    assert_eq!(world.st().members[&sid].pos, 4_000, "the seller holds the cover it was paid");

    // The seller buys back the same day: it nets the IOU, pays from its
    // balance, and owes the rest.
    let r = trade(
        &mut world,
        1,
        seller,
        outsider,
        json!({ "counterparty": n.to_string(), "you_are": "buyer", "amount": "150.00", "days": 30 }),
    );
    let (back_tx, _) = applied(&r);
    let back = world
        .sales
        .iter()
        .find(|s| s.tx_id == back_tx)
        .expect("the sale is recorded")
        .clone();
    assert_eq!((back.seller, back.buyer), (outsider, seller));
    assert_eq!((back.netted, back.balance, back.covered, back.iou), (6_000, 4_000, 0, 5_000), "{back:?}");
    for s in &world.sales {
        assert_eq!(s.netted + s.balance + s.covered + s.iou, s.amount, "{s:?}");
    }

    // At the close the first row reads as nothing like its booking: the
    // index's record is the booking's.
    let row = &world.st().contracts[&first_row];
    assert_eq!(row.uncovered, 0, "its IOU part netted since: {row:?}");
    let shape: serde_json::Value =
        serde_json::from_str(&edet_civitas::index::shape(&cfg).expect("the shape")).expect("json");
    let sale = &shape["day"]["sales"][0];
    for key in ["tx_id", "seller", "buyer", "amount", "netted", "balance", "covered", "iou", "contract"] {
        assert!(sale.get(key).is_some(), "the index writes {key}: {sale}");
    }
}

/// **A day's trades settle in an order that does not make a shortage, and a
/// declined offer does not erase its trade**: a person's sales are paid in
/// cash before its purchases, so a buyer whose customer pays it can pay its
/// supplier; an offer records the trade it is for, its side of it, and never
/// the person's other trade with the same party; and a trade whose every
/// offer is declined before the day closes is paid in cash at the close, once,
/// as one never recorded, while one whose offer still waits is not. The note
/// says so.
///
/// Mutations that bite: settle the purchases first in `settle_unrecorded`;
/// look a trade up by the other person alone, either side; drop
/// `settle_declined` from `close_tick`.
#[test]
fn a_day_s_sales_settle_before_its_purchases_and_a_declined_offer_falls_back_to_cash() {
    use edet_civitas::acts::{Act, ActResult};
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World, DECLINED_SO};
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let (me, other) = (1, 2);
    let (customer, supplier) = (7, 8);
    let errors = std::collections::BTreeMap::new();

    // Cash for the purchase only once the sale is paid.
    world.open_tick(1, vec![me]);
    world.persons[me].money.buy_from = Some((supplier, 6_000));
    world.persons[me].money.sell_to = Some((customer, 5_000));
    world.persons[me].money.town_sales.clear();
    for (i, cash) in [(me, 2_000), (customer, 100_000), (supplier, 100_000)] {
        world.economy.purses[i].cash = cash;
    }
    let seen = world.seen_of(me);
    world.run_day(1, me, &[], seen);
    assert!(world.settled.iter().all(|s| s.paid), "{:?}", world.settled);
    assert_eq!(cash_of(&world, me), 2_000 + 5_000 - 6_000);
    assert_eq!(world.traded.first().map(|t| t.seller), Some(me), "the sale first: {:?}", world.traded);

    // A purchase from and a sale to the same party, the sale recorded: the
    // purchase is paid in cash.
    world.open_tick(2, vec![me]);
    world.persons[me].money.buy_from = Some((other, 3_000));
    world.persons[me].money.sell_to = Some((other, 2_000));
    world.persons[me].money.town_sales.clear();
    for i in [me, other] {
        world.economy.purses[i].cash = 100_000;
    }
    let note = day_note(&world, me);
    assert!(note.contains("If every offer of it on edet is declined today"), "{note}");
    let mut day = Day::new(&world, &errors, me, 2);
    let to = world.persons[other].member.expect("a member").to_string();
    let a = day.call("offer_sale", &json!({ "counterparty": to, "you_are": "seller", "amount": "20.00", "days": 30 }));
    assert!(!a.is_error, "{}", a.text);
    let seen = world.seen_of(me);
    let r = world.run_day(2, me, &day.acts.clone(), seen);
    let ActResult::Opened { digest } = &r[0] else { panic!("{r:?}") };
    assert_eq!((cash_of(&world, me), cash_of(&world, other)), (97_000, 103_000), "the purchase was paid");
    let sale = world.traded.iter().find(|t| t.seller == me).expect("the sale");
    assert!(sale.recorded && sale.refs == vec![digest.clone()], "{sale:?}");

    // The other declines it the same day: the sale is paid in cash when the
    // day closes, once.
    let seen = world.seen_of(other);
    let r = world.run_day(2, other, &[Act::Decline { digest: digest.clone() }], seen);
    assert!(matches!(r.as_slice(), [ActResult::Declined { .. }]), "{r:?}");
    assert_eq!(cash_of(&world, me), 97_000, "nothing before the close");
    world.close_tick();
    world.close_tick();
    assert_eq!((cash_of(&world, me), cash_of(&world, other)), (99_000, 101_000), "paid at the close, once");
    let sale = world.traded.iter().find(|t| t.seller == me).expect("the sale");
    assert!(sale.declined && !sale.cash_short, "{sale:?}");
    assert_eq!(world.settled.iter().filter(|s| s.declined && s.paid).count(), 1, "{:?}", world.settled);
    let told = world.persons[me].news.join("\n");
    assert!(told.contains(&format!("{DECLINED_SO}member")) && told.contains("paid you 20.00 in cash"), "{told}");

    // An offer still waiting at the close leaves its trade to the ledger.
    world.open_tick(3, vec![me]);
    world.persons[me].money.buy_from = None;
    world.persons[me].money.sell_to = Some((other, 2_000));
    let mut day = Day::new(&world, &errors, me, 3);
    let a = day.call("offer_sale", &json!({ "counterparty": to, "you_are": "seller", "amount": "20.00", "days": 30 }));
    assert!(!a.is_error, "{}", a.text);
    let seen = world.seen_of(me);
    world.run_day(3, me, &day.acts.clone(), seen);
    world.close_tick();
    assert_eq!(cash_of(&world, me), 99_000, "a waiting offer is no decline");
    assert!(world.settled.is_empty(), "{:?}", world.settled);
}

/// **What a smaller offer leaves off edet of a day's trade is paid in cash
/// when the day ends**, to the same party, and only the part on edet falls
/// back to cash when its offer is declined. Counted as recorded whatever its
/// amount, a trade of 387 offered at 30 on edet left the other 357 neither
/// booked nor paid: the cooperative of probe 5 did so on day 36.
///
/// The signer is told beside the offer what declining it comes to
/// (`if_declined`).
///
/// Mutations that bite: leave `off_edet` zero in `settle_unrecorded`; settle
/// the whole amount in `settle_declined`; say the whole amount in
/// `if_declined`; say it of an offer its trade's refs do not hold; drop it
/// from `offer_line`; say it beside a service
/// (`a_service_is_the_anchor_s_on_edet_and_the_supplier_s_in_cash`).
#[test]
fn what_a_smaller_offer_leaves_off_edet_is_paid_in_cash() {
    use edet_civitas::acts::{Act, ActResult};
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let (me, other) = (1, 2);
    let errors = std::collections::BTreeMap::new();
    world.open_tick(1, vec![me]);
    world.persons[me].money.buy_from = None;
    world.persons[me].money.sell_to = Some((other, 5_000));
    world.persons[me].money.town_sales.clear();
    for i in [me, other] {
        world.economy.purses[i].cash = 100_000;
    }
    let note = day_note(&world, me);
    assert!(note.contains("What of it is not recorded on edet today is paid in cash"), "{note}");
    let mut day = Day::new(&world, &errors, me, 1);
    let to = world.persons[other].member.expect("a member").to_string();
    let a = day.call("offer_sale", &json!({ "counterparty": to, "you_are": "seller", "amount": "20.00", "days": 30 }));
    assert!(!a.is_error, "{}", a.text);
    let seen = world.seen_of(me);
    let r = world.run_day(1, me, &day.acts.clone(), seen);
    let ActResult::Opened { digest } = &r[0] else { panic!("{r:?}") };
    assert_eq!((cash_of(&world, me), cash_of(&world, other)), (103_000, 97_000), "the 30.00 left off edet");
    let sale = world.traded.iter().find(|t| t.seller == me).expect("the sale");
    assert!(sale.recorded && sale.amount == 5_000 && sale.off_edet == 3_000, "{sale:?}");
    assert!(matches!(world.settled.as_slice(), [s] if s.paid && s.amount == 3_000), "{:?}", world.settled);
    let told = world.persons[me].news.join("\n");
    assert!(told.contains("paid you 30.00 in cash"), "{told}");
    // The buyer is told beside the offer what declining it comes to: the
    // part on edet, in cash.
    let note = day_note(&world, other);
    assert!(
        note.contains(
            "It is today's trade between you: declined, you pay them 20.00 in cash for it when the day is over"
        ),
        "{note}"
    );

    // Declined, the 20.00 offered on edet is paid in cash at the close, and
    // nothing more.
    let seen = world.seen_of(other);
    world.run_day(1, other, &[Act::Decline { digest: digest.clone() }], seen);
    world.close_tick();
    assert_eq!((cash_of(&world, me), cash_of(&world, other)), (105_000, 95_000), "the whole 50.00, once");

    // Of two offers waiting for the buyer, only the one that records a
    // trade of the day is said to: a third member's offer, opened on its own
    // day before, was that day's trade and is no trade of today's.
    let third = (0..world.persons.len())
        .find(|&i| ![me, other].contains(&i) && world.persons[i].member.is_some())
        .expect("a third member");
    for (tick, i) in [(2, third), (3, me)] {
        world.open_tick(tick, vec![i]);
        draw(&mut world, i, other, true, 2_000);
        let mut day = Day::new(&world, &errors, i, tick);
        let a =
            day.call("offer_sale", &json!({ "counterparty": to, "you_are": "seller", "amount": "20.00", "days": 30 }));
        assert!(!a.is_error, "{}", a.text);
        let seen = world.seen_of(i);
        world.run_day(tick, i, &day.acts.clone(), seen);
        if tick == 2 {
            world.close_tick();
        }
    }
    let note = day_note(&world, other);
    assert_eq!(note.matches(" sent you: ").count(), 2, "{note}");
    assert_eq!(note.matches("It is today's trade between you").count(), 1, "{note}");
}

/// **A signer sees its own debts and the other party's default, as its
/// wallet knows it**: a notified session's note shows what an own day's shows
/// of the signer's debts, and every note that names a buyer in default to its
/// seller — an offer waiting for the seller's signature, the day's sale — says
/// so in the wallet's words, the amount as the signer's wallet is served it and
/// marked "≈" where it is rounded, "{name} is in default: {amount} unpaid since
/// day {day}." only where the wallet could date it (the amount exact, and the
/// rows naming that debtor it is served adding up to it), "{name} is in
/// default: {amount} unpaid." everywhere else; a buyer in default is labelled
/// so in place of its risk; a party in no default is said nothing of. A seller
/// in default is said nothing of to whoever pays it, as the wallet names only
/// the debtor it scores: not on the day's purchase, a service, a bill, nor an
/// offer it sends as seller. The ledger's record counts as accounts the
/// members that have not left.
///
/// Mutations that bite: drop `debts_due` from `notified_note`; drop the
/// default from `offer_line` or from the sale line; name a seller's default in
/// `offer_line`, on the purchase line, the service line or the bill line;
/// date a default the rows served do not add up to; drop the "≈"; show a
/// buyer in default's risk figure; count every row as an account in
/// `ledger_record`.
#[test]
fn a_signer_is_shown_its_own_debts_and_the_other_party_s_default() {
    use edet_civitas::acts::{Act, ActResult, Ask};
    use edet_civitas::prompt::{debts_due, in_default, ledger_record, notified_note, IN_DEFAULT};
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use edet_state::types::ContractStatus;
    use serde_json::json;

    // A debtor that bought on an IOU and never paid, and in default asks a
    // second founder, who owes a debt due the next day, to sell to it.
    let town = |seal: f64, twice: bool| {
        let mut cfg = config();
        cfg.seal_amounts = seal;
        let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
        let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
        let founders: Vec<usize> = world
            .persons
            .iter()
            .filter(|p| p.founder && !p.anchor)
            .map(|p| p.index)
            .collect();
        let plain: Vec<usize> = world
            .persons
            .iter()
            .filter(|p| p.member.is_some() && !p.founder)
            .map(|p| p.index)
            .collect();
        let (lender, signer, debtor) = (founders[0], founders[1], plain[0]);
        let member = |w: &World, i: usize| w.persons[i].member.expect("a member").to_string();
        world.open_tick(1, Vec::new());
        let to = member(&world, debtor);
        let r = trade(
            &mut world,
            1,
            lender,
            debtor,
            json!({ "counterparty": to, "you_are": "seller", "amount": "50.00", "days": 30 }),
        );
        assert!(matches!(r.as_slice(), [ActResult::Applied { .. }]), "{r:?}");
        if twice {
            // A second row of it, owed to the signer: the lender's is no
            // longer the whole of the default.
            let r = trade(
                &mut world,
                1,
                signer,
                debtor,
                json!({ "counterparty": to, "you_are": "seller", "amount": "20.00", "days": 30 }),
            );
            assert!(matches!(r.as_slice(), [ActResult::Applied { .. }]), "{r:?}");
        }
        world.open_tick(2, Vec::new());
        let from = member(&world, lender);
        let r = trade(
            &mut world,
            2,
            signer,
            lender,
            json!({ "counterparty": from, "you_are": "buyer", "amount": "30.00", "days": 30 }),
        );
        assert!(matches!(r.as_slice(), [ActResult::Applied { .. }]), "{r:?}");
        let d = world.persons[debtor].member.expect("a member");
        let due = world
            .st()
            .contracts
            .values()
            .find(|c| c.debtor == d)
            .map(|c| c.maturity_epoch)
            .expect("a row");
        let mut tick = 2;
        while world.st().epoch <= due {
            tick += 1;
            world.open_tick(tick, Vec::new());
        }
        assert!(
            world
                .st()
                .contracts
                .values()
                .any(|c| c.debtor == d && c.status == ContractStatus::Expired),
            "the debtor's row defaulted"
        );
        let to = member(&world, signer);
        let errors = std::collections::BTreeMap::new();
        draw(&mut world, debtor, signer, false, 1_000);
        let mut day = Day::new(&world, &errors, debtor, tick);
        let a =
            day.call("offer_sale", &json!({ "counterparty": to, "you_are": "buyer", "amount": "10.00", "days": 30 }));
        assert!(!a.is_error, "{}", a.text);
        let seen = world.seen_of(debtor);
        world.run_day(tick, debtor, &day.acts.clone(), seen);
        assert!(world.notified_today().contains(&signer));
        (world, lender, signer, debtor, plain[1], tick, due)
    };

    // Sealed: the signer, and the lender too, read the amount rounded up and
    // no day.
    let (mut world, lender, signer, debtor, leaver, tick, _) = town(1.0, false);
    let rounded = format!(" {} is in default: ≈ 64.00 unpaid.", world.name_of(debtor));
    assert_eq!(in_default(&world, signer, debtor), rounded);
    assert_eq!(in_default(&world, lender, debtor), rounded, "a party to the row reads the member's row sealed");
    assert_eq!(in_default(&world, signer, lender), "", "the lender is in no default");

    // The notified note: the request with the buyer's default in place of
    // its risk, and the signer's own debts as its own day's note shows them.
    let note = notified_note(&world, signer);
    let line = note
        .lines()
        .find(|l| l.contains("sent you:"))
        .unwrap_or_else(|| panic!("{note}"));
    // Said before what declining the day's trade comes to, which says that a
    // buyer short of the cash does not buy (`World::settle_in_cash`).
    assert!(line.contains(&rounded), "{line}");
    assert!(line.ends_with("if they have less your sale to them does not go through."), "{line}");
    assert!(line.contains(&format!("Your wallet shows \"{IN_DEFAULT}\" in place of their risk.")), "{line}");
    assert!(!line.contains("reads their risk at"), "{line}");
    let errors = std::collections::BTreeMap::new();
    let d = world.persons[debtor].member.expect("a member");
    let mut day = Day::new(&world, &errors, signer, tick);
    let row: serde_json::Value =
        serde_json::from_str(&day.call("member", &json!({ "member": d })).text).expect("a row");
    assert_eq!(row["risk"], IN_DEFAULT, "the members' view labels it too: {row}");
    let own = debts_due(&world, signer);
    assert!(own.contains("Falling due on the ledger") || own.contains("Past due"), "{own}");
    assert!(note.contains(&own), "{note}");

    // The own day's note: the waiting offer and the day's sale to the debtor
    // both say it; the day's purchase from it does not.
    world.persons[signer].money.buy_from = Some((debtor, 1_000));
    world.persons[signer].money.sell_to = Some((debtor, 1_000));
    let note = day_note(&world, signer);
    let buying = note
        .lines()
        .find(|l| l.starts_with("Your trade: you need"))
        .unwrap_or_else(|| panic!("{note}"));
    assert!(!buying.contains(IN_DEFAULT), "a buyer is told nothing of its seller's default: {buying}");
    let selling = note
        .lines()
        .find(|l| l.starts_with("Your trade: ") && l.contains("wants"))
        .unwrap_or_else(|| panic!("{note}"));
    assert!(selling.ends_with(&rounded), "{selling}");
    let offer = note
        .lines()
        .find(|l| l.contains("sent you:"))
        .unwrap_or_else(|| panic!("{note}"));
    assert!(offer.contains(&rounded), "{offer}");
    // A service the debtor supplies on edet, and a bill owed to it: nothing.
    let m = &mut world.persons[signer].money;
    (m.buy_from, m.buy_or, m.sell_to, m.town_bill_due) =
        (Some((debtor, 1_000)), Some(lender), None, Some((debtor, 1_000)));
    let note = day_note(&world, signer);
    for prefix in ["Your trade: you need", "Your bill:"] {
        let line = note.lines().find(|l| l.starts_with(prefix)).unwrap_or_else(|| panic!("{note}"));
        assert!(!line.contains(IN_DEFAULT), "{line}");
    }
    // The debtor offers a sale as seller: its buyer is told nothing of it.
    let to = world.persons[lender].member.expect("a member").to_string();
    draw(&mut world, debtor, lender, true, 1_000);
    let mut day = Day::new(&world, &errors, debtor, tick);
    let a = day.call("offer_sale", &json!({ "counterparty": to, "you_are": "seller", "amount": "10.00", "days": 30 }));
    assert!(!a.is_error, "{}", a.text);
    let seen = world.seen_of(debtor);
    world.run_day(tick, debtor, &day.acts.clone(), seen);
    assert!(world.notified_today().contains(&lender));
    let note = notified_note(&world, lender);
    let line = note
        .lines()
        .find(|l| l.contains("sent you:"))
        .unwrap_or_else(|| panic!("{note}"));
    assert!(!line.contains(IN_DEFAULT), "a buyer is told nothing of its seller's default: {line}");

    // An account is a member that has not left.
    let before = ledger_record(&world);
    let l = world.persons[leaver].member.expect("a member");
    // An exit is two acts: the first asks, the second leaves once the wait
    // has run, which the fixture lets fall due at once.
    let r = world.run_act(tick, leaver, &Act::Solo { ask: Ask::Exit });
    assert!(matches!(r, ActResult::Applied { .. }), "{r:?}");
    let epoch = world.st().epoch;
    world.d.0.st.members.get_mut(&l).expect("the leaver").exit_at = Some(epoch);
    let r = world.run_act(tick, leaver, &Act::Solo { ask: Ask::Exit });
    assert!(matches!(r, ActResult::Applied { .. }), "{r:?}");
    assert_eq!(world.st().members[&l].status, edet_state::types::MemberStatus::Exited);
    let accounts = |s: &str| {
        s.trim_start_matches("Edet so far: ")
            .split(' ')
            .next()
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or_else(|| panic!("{s}"))
    };
    assert_eq!(accounts(&ledger_record(&world)), accounts(&before) - 1, "{before}");
    assert_eq!(accounts(&before), world.st().members.len(), "{before}");

    // Unsealed: the amount is exact for everybody, and dated only for the
    // lender, whose row is the whole of the default.
    let (world, lender, signer, debtor, _, _, due) = town(0.0, false);
    let name = world.name_of(debtor);
    assert_eq!(in_default(&world, lender, debtor), format!(" {name} is in default: 50.00 unpaid since day {due}."));
    assert_eq!(in_default(&world, signer, debtor), format!(" {name} is in default: 50.00 unpaid."));
    // Two rows to two creditors: neither sees the whole, and neither dates it.
    let (world, lender, signer, debtor, _, _, _) = town(0.0, true);
    let name = world.name_of(debtor);
    for who in [lender, signer] {
        assert_eq!(in_default(&world, who, debtor), format!(" {name} is in default: 70.00 unpaid."));
    }
}

/// **A seller is told what its receipt pays first, as its wallet shows it**
/// (`tools::pays_first`, `due.ts::receiptPaysFirst`): a seller in default,
/// offered a sale, reads beside how it would be paid what of it goes to its
/// default and what is left to it, and the ledger pays exactly that when it
/// signs. Its own offer says it in the `offers` tool too, and its buyer is
/// told nothing of it. Sealed, the figures stand while the certain half of
/// the buyer's balance pays the sale, and otherwise the seller is told only
/// that what it is paid pays what it owes first; a dry run's figures are
/// exact sealed or not, its IOU part received by nobody.
///
/// Mutations that bite: drop the sentence from `offer_line`, or from the
/// `offers` tool; count the IOU part as received; take a sealed balance
/// whole; give figures on a bound; say a default as a debt; say it to a
/// buyer.
#[test]
fn a_seller_is_told_what_its_receipt_pays_first() {
    use edet_civitas::prompt::notified_note;
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use edet_state::types::ContractStatus;
    use serde_json::{json, Value};

    const GENERAL: &str = "What you are paid first pays what you owe, earliest due first; only what is left is yours.";
    const BALANCE: u64 = 10_000;
    // A debtor that bought 50.00 on an IOU and never paid it, and a founder
    // holding the cover it was paid for seating a neighbour.
    let town = |seal: f64| {
        let mut cfg = config();
        cfg.seal_amounts = seal;
        let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
        let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
        let founders: Vec<usize> = world
            .persons
            .iter()
            .filter(|p| p.founder && !p.anchor)
            .map(|p| p.index)
            .collect();
        let plain: Vec<usize> = world
            .persons
            .iter()
            .filter(|p| p.member.is_some() && !p.founder)
            .map(|p| p.index)
            .collect();
        let outsider = world.persons.iter().position(|p| p.member.is_none()).expect("an outsider");
        let (lender, buyer, debtor) = (founders[0], founders[1], plain[0]);
        world.open_tick(1, Vec::new());
        let to = world.persons[debtor].member.expect("a member").to_string();
        let r = trade(
            &mut world,
            1,
            lender,
            debtor,
            json!({ "counterparty": to, "you_are": "seller", "amount": "50.00", "days": 30 }),
        );
        assert!(matches!(r.as_slice(), [edet_civitas::acts::ActResult::Applied { .. }]), "{r:?}");
        let d = world.persons[debtor].member.unwrap();
        let mut tick = 1;
        while !world
            .st()
            .contracts
            .values()
            .any(|c| c.debtor == d && c.status == ContractStatus::Expired)
        {
            tick += 1;
            world.open_tick(tick, Vec::new());
        }
        let address = world.persons[outsider].address();
        let r = trade(
            &mut world,
            tick,
            buyer,
            outsider,
            json!({ "counterparty": address, "you_are": "seller", "amount": "100.00", "days": 30 }),
        );
        assert!(matches!(r.as_slice(), [edet_civitas::acts::ActResult::Applied { .. }]), "{r:?}");
        let b = world.persons[buyer].member.unwrap();
        assert_eq!(world.st().members[&b].pos, BALANCE, "the founder holds the cover it was paid");
        (world, debtor, buyer, d, tick, lender)
    };
    let owed = |world: &World, d: u64| -> u64 {
        world
            .st()
            .contracts
            .values()
            .filter(|c| c.debtor == d && matches!(c.status, ContractStatus::Active | ContractStatus::Expired))
            .map(|c| c.outstanding)
            .sum()
    };
    // The buyer offers to buy `amount` from the debtor; the debtor's line,
    // its `offers` row, and what the ledger did once it signed.
    let offered = |seal: f64, amount: &str| {
        let (mut world, debtor, buyer, d, tick, _) = town(seal);
        assert_eq!(owed(&world, d), 5_000, "the default is the whole of what the debtor owes");
        let errors = std::collections::BTreeMap::new();
        draw(&mut world, buyer, debtor, false, edet_civitas::parse_amount(amount).unwrap());
        let mut day = Day::new(&world, &errors, buyer, tick);
        let a = day.call(
            "offer_sale",
            &json!({ "counterparty": d.to_string(), "you_are": "buyer", "amount": amount, "days": 30 }),
        );
        assert!(!a.is_error, "{}", a.text);
        let seen = world.seen_of(buyer);
        world.run_day(tick, buyer, &day.acts.clone(), seen);
        let note = notified_note(&world, debtor);
        let line = note
            .lines()
            .find(|l| l.contains("sent you:"))
            .unwrap_or_else(|| panic!("{note}"))
            .to_string();
        let mut day = Day::new(&world, &errors, debtor, tick);
        let offers: Value = serde_json::from_str(&day.call("offers", &json!({})).text).expect("a view");
        let row = offers["awaiting_me"][0].clone();
        let s = day.call("sign_offer", &json!({ "ref": row["ref"] }));
        assert!(!s.is_error, "{}", s.text);
        let seen = world.seen_of(debtor);
        world.run_day(tick, debtor, &day.acts.clone(), seen);
        let paid = 5_000 - owed(&world, d);
        let left = world.st().members[&d].pos;
        (line, row, paid, left)
    };
    let said = |paid: u64, left: u64| {
        let rest = match left {
            0 => "nothing is left to you".to_string(),
            x => format!("{} is left to you, as negative debt", edet_civitas::fmt_minor(x)),
        };
        format!(
            "What you are paid first pays what you owe, earliest due first: {} to your default; {rest}.",
            edet_civitas::fmt_minor(paid)
        )
    };

    // Unsealed: the balance pays it, and the line is what the ledger does.
    let (line, row, paid, left) = offered(0.0, "30.00");
    assert_eq!((paid, left), (3_000, 0), "the receipt went to the default");
    let first = said(paid, left);
    assert_eq!(
        first,
        "What you are paid first pays what you owe, earliest due first: 30.00 to your default; nothing is left to you."
    );
    assert!(line.contains(&format!(" {first}")), "{line}");
    assert_eq!(row["pays_first"], first.as_str(), "the offers view says it too: {row}");
    let (line, _, paid, left) = offered(0.0, "70.00");
    assert_eq!((paid, left), (5_000, 2_000), "the default paid whole, the rest the seller's");
    assert!(line.contains(&said(paid, left)), "{line}");

    // A dry run's figures: the IOU part is paid to nobody now.
    let (line, _, paid, left) = offered(1.0, "120.00");
    assert!(paid + left < 12_000, "part of it was an IOU: {paid} {left}");
    assert!(line.contains(&said(paid, left)), "{line}");

    // Sealed: the 100.00 it holds is served as 128.00, of which 64.00 is
    // certain.
    let (line, _, paid, left) = offered(1.0, "30.00");
    assert!(line.contains(&said(paid, left)), "{line}");
    let (line, _, paid, left) = offered(1.0, "70.00");
    assert_eq!((paid, left), (5_000, 2_000));
    assert!(line.contains(GENERAL) && !line.contains("to your default"), "{line}");

    // Its own offer: said to it in the `offers` tool. Offered a purchase,
    // it is told nothing of what its seller is paid, holding standing and
    // debts of its own: it paid its default by a sale to the founder, which
    // staked it, and bought from the lender on that standing.
    let (mut world, debtor, buyer, d, tick, lender) = town(0.0);
    let b = world.persons[buyer].member.unwrap();
    let errors = std::collections::BTreeMap::new();
    let offer = |world: &mut World, from: usize, to: usize, amount: &str| {
        draw(world, from, to, true, edet_civitas::parse_amount(amount).unwrap());
        let mut day = Day::new(world, &errors, from, tick);
        let counterparty = world.persons[to].member.unwrap().to_string();
        let a = day.call(
            "offer_sale",
            &json!({ "counterparty": counterparty, "you_are": "seller", "amount": amount, "days": 30 }),
        );
        assert!(!a.is_error, "{}", a.text);
        let seen = world.seen_of(from);
        world.run_day(tick, from, &day.acts.clone(), seen);
    };
    offer(&mut world, debtor, buyer, "30.00");
    let mut day = Day::new(&world, &errors, debtor, tick);
    let offers: Value = serde_json::from_str(&day.call("offers", &json!({})).text).expect("a view");
    assert_eq!(offers["mine"][0]["pays_first"], said(3_000, 0).as_str(), "{offers}");
    let r = trade(
        &mut world,
        tick,
        buyer,
        debtor,
        json!({ "counterparty": d.to_string(), "you_are": "buyer", "amount": "70.00", "days": 30 }),
    );
    assert!(matches!(r.as_slice(), [edet_civitas::acts::ActResult::Applied { .. }]), "{r:?}");
    let to = world.persons[lender].member.unwrap().to_string();
    let r = trade(
        &mut world,
        tick,
        debtor,
        lender,
        json!({ "counterparty": to, "you_are": "buyer", "amount": "40.00", "days": 30 }),
    );
    assert!(matches!(r.as_slice(), [edet_civitas::acts::ActResult::Applied { .. }]), "{r:?}");
    assert!(
        owed(&world, d) > 0 && world.st().capacity_of(d) > 0.0,
        "{} {}",
        owed(&world, d),
        world.st().capacity_of(d)
    );
    offer(&mut world, buyer, debtor, "10.00");
    assert_ne!(b, d);
    let note = notified_note(&world, debtor);
    let line = note
        .lines()
        .find(|l| l.contains("sent you:"))
        .unwrap_or_else(|| panic!("{note}"));
    assert!(!line.contains("What you are paid first"), "a buyer is told nothing of it: {line}");
}

/// **A purchase from somebody who owes the buyer says what it pays down, as
/// the wallet does**: one that only nets is said to both sides as the
/// seller paying the buyer back (`World::sale_to_reader`, `txkind.repayToYou`
/// / `txkind.repayByYou`), with no payment to split, a remainder at dust
/// included; one that nets in part says first what it pays down, to each
/// side in its own words (`tools::cover_line`, `payment.netsBuy` /
/// `payment.netsSell`), then how the rest is paid. The ledger does what the
/// lines say.
///
/// Mutations that bite: drop the repayment wording for the buyer, or for the
/// seller; drop what it nets from the cover line; give the buyer the
/// seller's words; split a payment for a sale that only nets (`only_nets` as
/// false); read a remainder at dust as left over (`nets_entirely` without
/// dust).
#[test]
fn a_purchase_from_a_debtor_says_what_it_pays_down_as_the_wallet_does() {
    use edet_civitas::prompt::notified_note;
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use edet_state::types::ContractStatus;
    use serde_json::{json, Value};

    const BOOKS_NOTHING: &str = "earliest due first; no negative debt moves and nothing is booked";
    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut base = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let lender = base.persons.iter().position(|p| p.founder && !p.anchor).expect("a founder");
    let debtor = base
        .persons
        .iter()
        .position(|p| p.member.is_some() && !p.founder)
        .expect("a member");
    let (l, d) = (base.persons[lender].member.unwrap(), base.persons[debtor].member.unwrap());
    base.open_tick(1, Vec::new());
    // The debtor owes the lender 50.00 on an IOU.
    let r = trade(
        &mut base,
        1,
        lender,
        debtor,
        json!({ "counterparty": d.to_string(), "you_are": "seller", "amount": "50.00", "days": 30 }),
    );
    assert!(matches!(r.as_slice(), [edet_civitas::acts::ActResult::Applied { .. }]), "{r:?}");
    let owes = |w: &World, debtor: u64, creditor: u64| -> u64 {
        w.st()
            .contracts
            .values()
            .filter(|c| c.debtor == debtor && c.creditor == creditor)
            .filter(|c| matches!(c.status, ContractStatus::Active | ContractStatus::Expired))
            .map(|c| c.outstanding)
            .sum()
    };
    assert_eq!(owes(&base, d, l), 5_000, "{:?}", base.st().contracts);
    let errors = std::collections::BTreeMap::new();
    // The debtor offers the lender a sale of `amount`: the lender's request
    // line, both `offers` rows, and the ledger once the lender signs.
    let offered = |amount: &str| {
        let mut world = base.clone();
        draw(&mut world, debtor, lender, true, edet_civitas::parse_amount(amount).unwrap());
        let mut day = Day::new(&world, &errors, debtor, 1);
        let a = day.call(
            "offer_sale",
            &json!({ "counterparty": l.to_string(), "you_are": "seller", "amount": amount, "days": 30 }),
        );
        assert!(!a.is_error, "{}", a.text);
        let seen = world.seen_of(debtor);
        world.run_day(1, debtor, &day.acts.clone(), seen);
        let note = notified_note(&world, lender);
        let line = note
            .lines()
            .find(|line| line.contains("sent you:"))
            .unwrap_or_else(|| panic!("{note}"))
            .to_string();
        let mut day = Day::new(&world, &errors, debtor, 1);
        let mine: Value = serde_json::from_str(&day.call("offers", &json!({})).text).expect("a view");
        let mut day = Day::new(&world, &errors, lender, 1);
        let theirs: Value = serde_json::from_str(&day.call("offers", &json!({})).text).expect("a view");
        let row = theirs["awaiting_me"][0].clone();
        let s = day.call("sign_offer", &json!({ "ref": row["ref"] }));
        assert!(!s.is_error, "{}", s.text);
        let seen = world.seen_of(lender);
        world.run_day(1, lender, &day.acts.clone(), seen);
        (line, mine["mine"][0].clone(), row, world)
    };

    // It only nets: the seller pays the buyer back, and nothing is split.
    for (amount, left) in [("30.00", 2_000), ("50.01", 0)] {
        let (line, mine, row, world) = offered(amount);
        let paid = format!("member {d} pays down {amount} owed to you by selling to you, {BOOKS_NOTHING}");
        assert!(line.contains(&format!("sent you: {paid} (ref ")), "{line}");
        assert!(!line.contains("As it stands"), "{line}");
        assert_eq!(row["what"], paid.as_str(), "{row}");
        assert!(row.get("cover").is_none(), "{row}");
        let pays = format!("you pay down {amount} owed to member {l} by selling to them, {BOOKS_NOTHING}");
        assert_eq!(mine["what"], pays.as_str(), "{mine}");
        assert!(mine.get("cover").is_none(), "{mine}");
        assert_eq!(owes(&world, d, l), left, "{amount}: {:?}", world.st().contracts);
        assert_eq!(owes(&world, l, d), 0, "{amount}: nothing booked");
    }

    // It nets in part: what it pays down first, in each side's words, the
    // wallet's own.
    let (line, mine, row, world) = offered("80.00");
    let seller = format!("member {d}");
    let due = wallet_en("txkind.dueIn", &[("epochs", "30")]);
    let mut buy = wallet_en("txkind.saleByYou", &[("amount", "80.00"), ("seller", &seller), ("due", &due)]);
    buy[..1].make_ascii_lowercase();
    assert!(line.contains(&format!("sent you: {buy} (ref ")), "{line}");
    let buys = [
        wallet_en("payment.netsBuy", &[("amount", "50.00"), ("seller", &seller)]),
        wallet_en("payment.iouBuy", &[("amount", "30.00"), ("seller", &seller)]),
    ]
    .join(" ");
    assert!(line.contains(&format!("As it stands: {buys}")), "{line}");
    assert_eq!(format!("{}.", row["cover"].as_str().unwrap_or_default()), buys, "{row}");
    let buyer = format!("member {l}");
    let sells = [
        wallet_en("payment.netsSell", &[("amount", "50.00"), ("buyer", &buyer)]),
        wallet_en("payment.iouSellAtMost", &[("amount", "30.00"), ("buyer", &buyer)]),
    ]
    .join(" ");
    assert_eq!(format!("{}.", mine["cover"].as_str().unwrap_or_default()), sells, "{mine}");
    assert_eq!(owes(&world, d, l), 0, "the debtor's IOU is paid down whole");
    assert_eq!(owes(&world, l, d), 3_000, "the rest is an IOU the buyer owes");
}

/// **A buyer reads how a purchase is paid in its wallet's own words**: the
/// request as `txkind.saleByYou` (`World::sale_to_reader`), and how it would
/// be paid as the wallet's payment line says it to a buyer, sentence by
/// sentence in its order (`tools::cover_line`, `PaymentLine.svelte`,
/// direction `buy`), read here off `en.json`: what its negative debt pays,
/// the cover, the IOU the seller holds on it, a term past the cover horizon
/// or none, and a first purchase a member stands behind, said with that
/// member's limit and no figure only that member reads. Its seller reads the
/// same purchase in its own wallet's words.
///
/// Mutations that bite: give the buyer the seller's line in `cover_line`;
/// change a word of a buyer sentence; drop the beyond-horizon sentence; say a
/// stood-behind first purchase as a figure.
#[test]
fn a_buyer_reads_how_a_purchase_is_paid_in_its_wallets_words() {
    use edet_civitas::fmt_minor;
    use edet_civitas::tools::{cover_line, split};
    use edet_civitas::world::{genesis, World};
    use edet_state::state::State;
    use edet_state::tx::Tx;
    use edet_state::types::{MemberId, Party};
    use serde_json::{json, Value};

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, Vec::new());
    let founders: Vec<usize> = world
        .persons
        .iter()
        .filter(|p| p.founder && !p.anchor)
        .map(|p| p.index)
        .collect();
    let (founder, seller) = (founders[0], founders[1]);
    let buyer = world
        .persons
        .iter()
        .position(|p| p.member.is_some() && !p.founder)
        .expect("a member");
    let outsiders: Vec<usize> = world.persons.iter().filter(|p| p.member.is_none()).map(|p| p.index).collect();
    // A founder earns a balance by seating a neighbour, on its standing, and
    // pays the buyer from it, which leaves the buyer a balance and no
    // capacity, and the neighbour, which pays down the debt its first
    // purchase left and frees the standing behind it as its capacity. The
    // seller stands behind the first purchase of another neighbour it buys
    // from.
    let address = world.persons[outsiders[0]].address();
    trade(
        &mut world,
        1,
        founder,
        outsiders[0],
        json!({ "counterparty": address, "you_are": "seller", "amount": "1132.10", "days": 30 }),
    );
    for (whom, amount) in [(buyer, "500.00"), (outsiders[0], "632.10")] {
        let to = world.persons[whom].member.expect("a member").to_string();
        trade(
            &mut world,
            1,
            founder,
            whom,
            json!({ "counterparty": to, "you_are": "buyer", "amount": amount, "days": 30 }),
        );
    }
    let address = world.persons[outsiders[1]].address();
    trade(
        &mut world,
        1,
        seller,
        outsiders[1],
        json!({ "counterparty": address, "you_are": "buyer", "amount": "40.00", "days": 30 }),
    );
    let id = |i: usize| world.persons[i].member.expect("a member");
    let (b, s, c, n) = (id(buyer), id(seller), id(outsiders[0]), id(outsiders[1]));
    let st = world.st();
    let sale = |seller: MemberId, buyer: MemberId, amount: u64, term: u64| {
        let tx = Tx::Sale {
            seller: Party::Member(seller),
            buyer: Party::Member(buyer),
            amount: State::from_minor(amount),
            maturity_epochs: term,
            arb: None,
            offline: None,
        };
        serde_json::to_value(tx).expect("a tx")
    };
    let said = |person: usize, tx: &Value| format!("{}.", cover_line(&world, person, tx, None).expect("a line"));
    let pay = |key: &str, values: &[(&str, &str)]| wallet_en(&format!("payment.{key}"), values);
    let own = |id: MemberId| {
        move |m: MemberId, field: &str| {
            edet_view::disclose::member(st, m, Some(id))
                .get(field)
                .and_then(Value::as_f64)
                .map_or(0, State::to_minor)
        }
    };
    let named = format!("member {s}");
    let iou = pay("iouBuy", &[("amount", "30.00"), ("seller", &named)]);

    // From its negative debt, then an IOU; its seller reads it in the third
    // person.
    let balance = own(b)(b, "balance");
    assert_eq!((balance, own(b)(b, "capacity")), (50_000, 0), "a balance and no capacity");
    let from_balance = pay("balanceBuy", &[("amount", "500.00")]);
    let tx = sale(s, b, 53_000, 30);
    assert_eq!(said(buyer, &tx), [from_balance.clone(), iou.clone()].join(" "));
    let buyer_named = format!("member {b}");
    let theirs = said(seller, &tx);
    assert!(
        theirs.starts_with(&pay("balanceSell", &[("amount", "512.00"), ("buyer", &buyer_named)]))
            && theirs.contains(&pay("iouSellAtMost", &[("amount", "274.00"), ("buyer", &buyer_named)])),
        "{theirs}"
    );

    // Past the cover horizon, and with no due date.
    let horizon = st.params.cover_horizon_epochs();
    let past = pay("beyondHorizon", &[("horizon", &horizon.to_string())]);
    let tx = sale(s, b, 53_000, horizon + 1);
    assert_eq!(said(buyer, &tx), [from_balance.clone(), past, iou.clone()].join(" "));
    let tx = sale(s, b, 53_000, 0);
    assert_eq!(said(buyer, &tx), [from_balance, pay("noTerm", &[])].join(" "));

    // The request it signs.
    let tx: Tx = serde_json::from_value(sale(s, b, 53_000, 30)).expect("a sale");
    let due = wallet_en("txkind.dueIn", &[("epochs", "30")]);
    let mut buy = wallet_en("txkind.saleByYou", &[("amount", "530.00"), ("seller", &named), ("due", &due)]);
    buy[..1].make_ascii_lowercase();
    assert_eq!(world.sale_to_reader(buyer, &tx), Some(buy));

    // The cover, then an IOU.
    let capacity = own(c)(c, "capacity");
    let parts = split(st, Some(s), Some(c), capacity + 3_000, 30, &own(c));
    assert_eq!((parts.balance, parts.covered, parts.iou), (0, capacity, 3_000), "{parts:?}");
    let covered = pay("coveredBuy", &[("amount", &fmt_minor(capacity))]);
    assert_eq!(said(outsiders[0], &sale(s, c, capacity + 3_000, 30)), [covered, iou].join(" "));

    // A first purchase the seller stands behind, read by the neighbour it
    // seated: that member's limit, not what it may confer.
    let stood = pay("coverStoodBuy", &[("member", &named), ("limit", "40.00"), ("seller", &format!("member {b}"))]);
    assert_eq!(said(outsiders[1], &sale(b, n, 10_000, 30)), stood);
}

/// **A seller reads how a sale is paid in its wallet's own words**: how it
/// would be paid as the wallet's payment line says it to a seller, sentence
/// by sentence in its order (`tools::cover_line`, `PaymentLine.svelte`,
/// direction `sell`), read here off `en.json`: the buyer's negative debt as
/// served, sealed, and at most what its certain half leaves as an IOU; a dry
/// run's figures exact; a term past the cover horizon or none; a sale its
/// buyer's negative debt pays in full; the cover up to its served figure; a
/// newcomer's first purchase on the seller's own standing; and one another
/// member stands behind, said with that member's limit and no figure.
///
/// Mutations that bite: read sealed figures as exact (`bounds` false); give
/// the seller the buyer's line in `cover_line`; change a word of a seller
/// sentence; say the cover before the buyer's negative debt; read a cover
/// another member stands behind off the buyer's capacity; drop the sentence
/// that says it is paid in full.
#[test]
fn a_seller_reads_how_a_sale_is_paid_in_its_wallets_words() {
    use edet_civitas::fmt_minor;
    use edet_civitas::tools::{cover_line, Booked};
    use edet_civitas::world::{genesis, World};
    use edet_state::state::State;
    use edet_state::tx::Tx;
    use edet_state::types::{MemberId, Party};
    use serde_json::{json, Value};

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, Vec::new());
    let founders: Vec<usize> = world
        .persons
        .iter()
        .filter(|p| p.founder && !p.anchor)
        .map(|p| p.index)
        .collect();
    let (founder, seller) = (founders[0], founders[1]);
    let buyer = world
        .persons
        .iter()
        .position(|p| p.member.is_some() && !p.founder)
        .expect("a member");
    let outsiders: Vec<usize> = world.persons.iter().filter(|p| p.member.is_none()).map(|p| p.index).collect();
    // As a buyer reads it (`a_buyer_reads_how_a_purchase_is_paid_in_its_
    // wallets_words`): the buyer holds a balance and no capacity, a
    // neighbour a capacity, and another neighbour's first purchase the
    // seller stands behind.
    let address = world.persons[outsiders[0]].address();
    trade(
        &mut world,
        1,
        founder,
        outsiders[0],
        json!({ "counterparty": address, "you_are": "seller", "amount": "1132.10", "days": 30 }),
    );
    for (whom, amount) in [(buyer, "500.00"), (outsiders[0], "632.10")] {
        let to = world.persons[whom].member.expect("a member").to_string();
        trade(
            &mut world,
            1,
            founder,
            whom,
            json!({ "counterparty": to, "you_are": "buyer", "amount": amount, "days": 30 }),
        );
    }
    let address = world.persons[outsiders[1]].address();
    trade(
        &mut world,
        1,
        seller,
        outsiders[1],
        json!({ "counterparty": address, "you_are": "buyer", "amount": "40.00", "days": 30 }),
    );
    let id = |i: usize| world.persons[i].member.expect("a member");
    let (b, s, c, n) = (id(buyer), id(seller), id(outsiders[0]), id(outsiders[1]));
    let st = world.st();
    let sale = |seller: MemberId, buyer: Party, amount: u64, term: u64| {
        let tx = Tx::Sale {
            seller: Party::Member(seller),
            buyer,
            amount: State::from_minor(amount),
            maturity_epochs: term,
            arb: None,
            offline: None,
        };
        serde_json::to_value(tx).expect("a tx")
    };
    let to = |m: MemberId| Party::Member(m);
    let said = |person: usize, tx: &Value, booked: Option<Booked>| {
        format!("{}.", cover_line(&world, person, tx, booked).expect("a line"))
    };
    let pay = |key: &str, values: &[(&str, &str)]| wallet_en(&format!("payment.{key}"), values);
    let served = |m: MemberId, by: MemberId, field: &str| {
        let row = edet_view::disclose::member(st, m, Some(by));
        field.split('.').fold(&row, |v, k| &v[k]).as_f64().map_or(0, State::to_minor)
    };
    let named = |m: MemberId| format!("member {m}");
    let (of_b, of_s, of_n) = (named(b), named(s), named(n));
    let sell = |key: &str, amount: u64, whom: &str| pay(key, &[("amount", &fmt_minor(amount)), ("buyer", whom)]);

    // Sealed: the buyer's negative debt as served, and at most what its
    // certain half leaves as an IOU.
    let balance = served(b, s, "balance");
    assert!(balance > 50_000, "served rounded up: {balance}");
    let left = 53_000 - balance / 2;
    let sealed = [sell("balanceSell", balance, &of_b), sell("iouSellAtMost", left, &of_b)];
    assert_eq!(said(seller, &sale(s, to(b), 53_000, 30), None), sealed.join(" "));

    // A dry run's own figures, exact.
    let booked = Booked { covered: 1_000, uncovered: 2_000 };
    let exact = [sell("balanceSell", 50_000, &of_b), sell("coveredSell", 1_000, &of_b), sell("iouSell", 2_000, &of_b)];
    assert_eq!(said(seller, &sale(s, to(b), 53_000, 30), Some(booked)), exact.join(" "));

    // Past the cover horizon, and with no due date.
    let horizon = st.params.cover_horizon_epochs();
    let past = pay("beyondHorizon", &[("horizon", &horizon.to_string())]);
    let tx = sale(s, to(b), 53_000, horizon + 1);
    assert_eq!(said(seller, &tx, None), [sealed[0].clone(), past, sealed[1].clone()].join(" "));
    let tx = sale(s, to(b), 53_000, 0);
    assert_eq!(said(seller, &tx, None), [sealed[0].clone(), pay("noTerm", &[])].join(" "));

    // What the certain half of its negative debt pays is paid in full.
    let full = [sell("balanceSell", 20_000, &of_b), pay("paidInFull", &[])];
    assert_eq!(said(seller, &sale(s, to(b), 20_000, 30), None), full.join(" "));

    // The cover up to its served figure, and at most what its certain half
    // leaves.
    let capacity = served(c, s, "capacity");
    assert!(capacity > 0 && served(c, s, "balance") == 0, "a capacity and no balance");
    let amount = capacity + 3_000;
    let of_c = named(c);
    let up_to = [sell("coveredSellUpTo", capacity, &of_c), sell("iouSellAtMost", amount - capacity / 2, &of_c)];
    assert_eq!(said(seller, &sale(s, to(c), amount, 30), None), up_to.join(" "));

    // A newcomer's first purchase, on the seller's own standing.
    let key = world.persons[outsiders[2]].key;
    let newcomer = world.party_name(&Party::Key(key));
    let guarantee = [sell("coveredSellGuarantee", 1_000, &newcomer), pay("paidInFull", &[])];
    assert_eq!(said(seller, &sale(s, Party::Key(key), 1_000, 30), None), guarantee.join(" "));

    // A first purchase another member stands behind, read by a member that
    // does not: that member's limit as served, and no figure.
    assert_eq!(served(n, b, "capacity"), 0, "no capacity of its own");
    let limit = fmt_minor(served(n, b, "stood.up_to"));
    let stood = pay("coverStoodSellUnknown", &[("member", &of_s), ("limit", &limit), ("buyer", &of_n)]);
    let theirs = said(buyer, &sale(b, to(n), 10_000, 30), None);
    assert!(theirs.ends_with(&stood) && !theirs.contains("covered by the community on"), "{theirs}");
}

/// **A debtor's note and tools say only what the ledger does**: a covered
/// purchase that defaulted is a piece its seed member holds while it still
/// owes the community its share, and the note says no repayment in kind
/// reaches it until that is paid, and what does; `repay` naming it is
/// refused with why and with what a repayment to that member would reach; a
/// repayment naming what it does reach is told what it pays down as it
/// stands; and when it is applied both parties are told what it paid, row by
/// row.
///
/// Mutations that bite: drop the piece's clause from `debts_due`; let
/// `repay` take a contract it cannot reach; drop `paid_line` from the line
/// `complete` tells the parties.
#[test]
fn a_debtor_is_told_what_a_repayment_reaches_and_what_it_paid() {
    use edet_civitas::prompt::{debts_due, DEBTS_PAID_BY, REPAY_BY_TODAYS_SALE};
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use edet_state::types::{ContractStatus, Owed};
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let seed = world
        .persons
        .iter()
        .position(|p| p.founder && !p.anchor)
        .expect("a seed member");
    let plain: Vec<usize> = world
        .persons
        .iter()
        .filter(|p| p.member.is_some() && !p.founder)
        .map(|p| p.index)
        .collect();
    let (home, other) = (plain[0], plain[1]);
    let (s, h) = (world.persons[seed].member.expect("a member"), world.persons[home].member.expect("a member"));
    let errors = std::collections::BTreeMap::new();
    let ask = |who: u64, side: &str, amount: u64, days: u64| json!({ "counterparty": who.to_string(), "you_are": side, "amount": edet_civitas::fmt_minor(amount), "days": days });
    // A repayment is the home's own day's sale to the seed member
    // (`Day::act`): the home is on the day's schedule, selling them that much.
    let repay = |world: &mut World, tick: u64, contract: u64, amount: u64| {
        if !world.schedule.contains(&home) {
            world.schedule.push(home);
        }
        let m = &mut world.persons[home].money;
        m.sell_to = Some((seed, amount));
        m.sell_carried = false;
        m.buy_from = None;
        m.town_sales.clear();
        m.town_bill_due = None;
        let mut day = Day::new(world, &errors, home, tick);
        let a = day.call("repay", &json!({ "contract": contract, "amount": edet_civitas::fmt_minor(amount) }));
        assert!(!a.is_error, "{}", a.text);
        let seen = world.seen_of(home);
        world.run_day(tick, home, &day.acts.clone(), seen);
        let mut day = Day::new(world, &errors, seed, tick);
        let offers: serde_json::Value = serde_json::from_str(&day.call("offers", &json!({})).text).expect("a view");
        let reference = offers["awaiting_me"][0]["ref"].as_str().expect("it waits").to_string();
        let signed = day.call("sign_offer", &json!({ "ref": reference }));
        assert!(!signed.is_error, "{}", signed.text);
        let seen = world.seen_of(seed);
        world.run_day(tick, seed, &day.acts.clone(), seen);
        (a.text, signed.text)
    };

    // The home earns standing the one way there is: an IOU repaid in kind.
    world.open_tick(1, Vec::new());
    trade(&mut world, 1, seed, home, ask(h, "seller", 20_000, 30));
    world.open_tick(2, Vec::new());
    let first = world
        .st()
        .contracts
        .values()
        .find(|c| c.debtor == h)
        .map(|c| c.id)
        .expect("the IOU");
    repay(&mut world, 2, first, 20_000);
    let cap = edet_state::state::State::to_minor(world.st().capacity_of(h));
    assert!(cap > 0, "the repayment staked the home");
    // A purchase covered whole, an IOU due later, and the seed member's
    // balance spent, so its share of a default stands as a leg.
    world.open_tick(3, Vec::new());
    trade(&mut world, 3, seed, home, ask(h, "seller", cap, 30));
    world.open_tick(4, Vec::new());
    trade(&mut world, 4, seed, home, ask(h, "seller", 10_000, 40));
    let held = world.st().members[&s].pos;
    trade(&mut world, 4, other, seed, ask(s, "seller", held, 30));
    assert_eq!(world.st().members[&s].pos, 0);
    let (covered, iou) = {
        let mine: Vec<_> = world
            .st()
            .contracts
            .values()
            .filter(|c| c.debtor == h && c.outstanding > 0)
            .collect();
        let covered = mine
            .iter()
            .find(|c| c.covered)
            .map(|c| (c.id, c.maturity_epoch))
            .expect("covered");
        let iou = mine.iter().find(|c| !c.covered).map(|c| c.id).expect("the IOU");
        (covered, iou)
    };
    let mut tick = 4;
    while world.st().epoch <= covered.1 {
        tick += 1;
        world.open_tick(tick, Vec::new());
    }
    let st = world.st();
    let piece = st
        .contracts
        .values()
        .find(|c| {
            c.debtor == h
                && c.creditor == s
                && c.owed == Owed::Creditor
                && c.status == ContractStatus::Expired
                && edet_state::in_kind_part(st, c) < c.creditor_part()
        })
        .map(|c| c.id)
        .unwrap_or_else(|| panic!("a piece of the default: {:?}", st.contracts.values().collect::<Vec<_>>()));
    assert_eq!(edet_state::in_kind_part(st, &st.contracts[&piece]), 0, "the seed member's share stands");
    let piece_owed = st.contracts[&piece].outstanding;

    // The note: the piece, what reaches it and what does not.
    let note = debts_due(&world, home);
    let line = note
        .lines()
        .find(|l| l.starts_with(&format!("- contract {piece}:")))
        .unwrap_or_else(|| panic!("{note}"));
    assert!(
        line.contains(
            "still owes the community its share of this default, and until that is paid no repayment in kind \
                       reaches it: negative debt you are paid does"
        ),
        "{line}"
    );
    assert!(note.contains(DEBTS_PAID_BY) && note.contains(REPAY_BY_TODAYS_SALE), "{note}");

    // `repay` naming the piece is refused, and says what it would reach.
    let mut day = Day::new(&world, &errors, home, tick);
    let refused = day.call("repay", &json!({ "contract": piece, "amount": "50.00" }));
    assert!(refused.is_error, "{}", refused.text);
    assert!(refused.text.contains("still owes the community its share of the default"), "{}", refused.text);
    assert!(refused.text.contains("in kind, earliest due first: contract "), "{}", refused.text);
    assert!(refused.text.contains(&format!("contract {iou}, 100.00, due day")), "{}", refused.text);
    let listed = refused.text.split("earliest due first: ").nth(1).unwrap_or_default();
    assert!(!listed.contains(&format!("contract {piece},")), "{}", refused.text);

    // Naming the IOU it reaches: told what it pays down, earliest due first
    // and not the contract it names alone, and when it is applied both are
    // told what it paid, as the ledger's rows moved.
    let owed = |w: &World| -> std::collections::BTreeMap<u64, u64> {
        w.st()
            .contracts
            .values()
            .filter(|c| c.debtor == h)
            .map(|c| (c.id, c.outstanding))
            .collect()
    };
    let was = owed(&world);
    let (asked, signed) = repay(&mut world, tick, iou, 5_000);
    let now = owed(&world);
    let moved: Vec<String> = was
        .iter()
        .filter(|(id, w)| now[id] < **w)
        .map(|(id, w)| format!("contract {id} by {}", edet_civitas::fmt_minor(w - now[id])))
        .collect();
    assert!(moved.iter().any(|m| m.starts_with(&format!("contract {iou} by"))), "{moved:?}");
    assert!(asked.contains(&format!("earliest due first: {}.", moved.join(", "))), "{asked}");
    let paid = format!(
        "How it was paid: 50.00 netted against what {} owed {} in kind. Of what {} owed, it paid down {}.",
        world.name_of(home),
        world.name_of(seed),
        world.name_of(home),
        moved.join(", ")
    );
    assert!(signed.contains(&paid), "{signed}");
    let told = world.persons[home].news.join("\n");
    assert!(told.contains(&paid), "{told}");
    assert_eq!(world.st().contracts[&piece].outstanding, piece_owed, "the piece is untouched");
}

/// **An offer is listed only while it can be signed**: a note lists an offer
/// waiting for its reader once, and not after it was declined, signed or
/// lapsed, whichever session decided it.
///
/// Mutation that bites: tell the parties of an offer in their news when it
/// is opened, as a line the note carries until their next own day.
#[test]
fn an_offer_is_listed_only_while_it_can_be_signed() {
    use edet_civitas::acts::{Act, ActResult};
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let opener = world.persons.iter().position(|p| p.founder && !p.anchor).expect("a founder");
    let reader = world
        .persons
        .iter()
        .position(|p| p.member.is_some() && !p.founder)
        .expect("a member");
    let to = world.persons[reader].member.expect("a member").to_string();
    let errors = std::collections::BTreeMap::new();
    world.open_tick(1, Vec::new());
    let opened_on = world.st().epoch;
    let mut refs = Vec::new();
    for amount in ["10.00", "11.00", "12.00"] {
        draw(&mut world, opener, reader, true, edet_civitas::parse_amount(amount).expect("an amount"));
        let mut day = Day::new(&world, &errors, opener, 1);
        let a =
            day.call("offer_sale", &json!({ "counterparty": to, "you_are": "seller", "amount": amount, "days": 30 }));
        assert!(!a.is_error, "{}", a.text);
        let seen = world.seen_of(opener);
        match world.run_day(1, opener, &day.acts.clone(), seen).as_slice() {
            [ActResult::Opened { digest }] => refs.push(digest.clone()),
            other => panic!("{other:?}"),
        }
    }
    let listed = |w: &World, r: &str| day_note(w, reader).matches(&format!("(ref {})", &r[..12])).count();
    assert!(refs.iter().all(|r| listed(&world, r) == 1), "{}", day_note(&world, reader));

    // Declined, and signed, in a session that is no own day of the reader's.
    let seen = world.seen_of(reader);
    let decided = world.run_day(
        1,
        reader,
        &[Act::Decline { digest: refs[0].clone() }, Act::Sign { digest: refs[1].clone() }],
        seen,
    );
    assert!(matches!(decided.as_slice(), [ActResult::Declined { .. }, ActResult::Applied { .. }]), "{decided:?}");
    world.open_tick(2, vec![reader]);
    assert_eq!((listed(&world, &refs[0]), listed(&world, &refs[1])), (0, 0), "{}", day_note(&world, reader));
    assert_eq!(listed(&world, &refs[2]), 1, "{}", day_note(&world, reader));

    // Past its window it can no longer be signed, and is not listed.
    let window = opened_on + edet_kernel::constants::MAX_TX_LIFETIME_EPOCHS;
    let mut tick = 2;
    while world.st().epoch <= window {
        tick += 1;
        world.open_tick(tick, vec![reader]);
    }
    assert_eq!(listed(&world, &refs[2]), 0, "{}", day_note(&world, reader));
}

/// **The anchor's two directions are two dials**: a home's purchase is
/// moved to the anchor at one, its sale at the other, two coins whatever the
/// dials so no other draw moves; with the sell dial at zero no sale is moved
/// to the anchor and purchases still are; a configuration that names only
/// `anchor_ppm` draws both at its value, as it always did; each dial is
/// refused past everybody, or with no anchor to trade with.
///
/// Mutations that bite: draw the sale's coin against the buy dial; read an
/// absent dial as zero instead of `anchor_ppm`.
#[test]
fn the_anchor_s_two_directions_are_two_dials() {
    use edet_civitas::config::{deck, load_cards, Household, SocialConfig};
    use edet_civitas::world::economy::{Economy, PPM};
    use edet_civitas::world::social::Social;

    let cfg = config();
    let mut plain = cfg.social.clone();
    plain.stranger_size_pct = None;
    let names: Vec<String> = deck(&load_cards(&cfg).expect("the deck loads"))
        .iter()
        .map(|c| c.name.clone())
        .cycle()
        .take(60)
        .collect();
    let social = Social::found(&plain, 11, &names);
    let town = || {
        let mut e = Economy::new(&cfg.economy, 11);
        for i in 0..names.len() {
            e.open_purse(i, &Household::default());
        }
        e.anchor = Some(0);
        e
    };
    let draws = |s: &SocialConfig| {
        let mut e = town();
        (1..=300).map(|tick| e.open_day(tick, &social, s, &[])).collect::<Vec<_>>()
    };
    let buys_only = SocialConfig { buys_from_anchor_ppm: Some(600_000), sells_to_anchor_ppm: Some(0), ..plain.clone() };
    let (base, only) = (draws(&plain), draws(&buys_only));
    let (mut moved, mut could) = (0u64, 0u64);
    for (b, o) in base.iter().zip(&only) {
        for (i, (x, y)) in b.iter().zip(o).enumerate().skip(1) {
            assert_eq!(x.sell_to, y.sell_to, "person {i}'s sale moved with the sell dial at zero");
            if let (Some((j0, _)), Some((j1, _))) = (x.buy_from, y.buy_from) {
                could += u64::from(j0 != 0);
                moved += u64::from(j1 != j0);
            }
        }
    }
    let share = moved as f64 / could as f64;
    assert!((share - 600_000.0 / PPM as f64).abs() < 0.02, "{moved} of {could} purchases moved to the anchor");

    // Only the old dial: both at its value, the draws of both dials named.
    let old: SocialConfig = serde_json::from_value({
        let mut v = serde_json::to_value(SocialConfig { anchor_ppm: 600_000, ..plain.clone() }).expect("json");
        let o = v.as_object_mut().expect("an object");
        o.remove("buys_from_anchor_ppm");
        o.remove("sells_to_anchor_ppm");
        v
    })
    .expect("a configuration that names only the old dial reads");
    let both = SocialConfig {
        anchor_ppm: 0,
        buys_from_anchor_ppm: Some(600_000),
        sells_to_anchor_ppm: Some(600_000),
        ..plain.clone()
    };
    assert_eq!(format!("{:?}", draws(&old)), format!("{:?}", draws(&both)), "the old dial is both");
    assert_ne!(format!("{:?}", draws(&old)), format!("{:?}", base));

    let mut bad = cfg.clone();
    bad.model.model = "m".into();
    bad.social.sells_to_anchor_ppm = Some(1_000_001);
    assert!(bad.check().is_err());
    bad.social.sells_to_anchor_ppm = Some(0);
    bad.social.buys_from_anchor_ppm = Some(500_000);
    assert!(bad.check().is_ok());
    bad.anchor = false;
    assert!(bad.check().is_err(), "a dial with no anchor to trade with");
}

/// **The readout says what the paper's axes ask** (`shortfall`): of what
/// the homes pay for on their lived days, the share the town sells them —
/// their purchases over those and the bills their notes carried — and the
/// anchor's two directions, what it sells the homes and buys from them, with
/// the share of its buying its cash could not settle. The bills are what the
/// lived notes say fell due; a town with no trade buys nothing from itself,
/// one with no bills buys all it pays for there; the anchor sells to the
/// homes as its buy dial says and buys from them as its sell dial does; a
/// town holding nothing cannot settle one of the anchor's purchases.
///
/// Mutations that bite: read the bills after the day spends them, or count
/// the anchor's; count the anchor's sales to the homes as its buying.
#[test]
fn the_readout_says_the_homes_inputs_from_the_town_and_the_anchor_s_two_directions() {
    use edet_civitas::shortfall::{read, Days};
    use edet_civitas::world::{genesis, schedule, World};

    let mut cfg = config();
    cfg.social.anchor_ppm = 300_000;
    let ticks = 40;
    let r = read(&cfg, ticks, Days::Scheduled).expect("the readout");

    // The bills the homes' lived notes said fell due, recounted off the notes.
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut w = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let anchor = w.persons.iter().position(|p| p.anchor).expect("an anchor");
    let mut said = vec![0u64; r.homes_bills_by_term.len()];
    for tick in 1..=ticks {
        let living = schedule::today(&w, tick);
        w.open_tick(tick, living.clone());
        for &p in &living {
            if p != anchor {
                let note = day_note(&w, p);
                if let Some(rest) = note.split("bills of ").nth(1) {
                    let amount = rest.split(' ').next().expect("an amount");
                    said[((tick - 1) / 30) as usize] += edet_civitas::parse_amount(amount).expect("an amount");
                }
            }
            let seen = w.seen_of(p);
            w.run_day(tick, p, &[], seen);
        }
        w.close_tick();
    }
    assert_eq!(r.homes_bills_by_term, said, "the bills the notes carried");
    assert!(said.iter().sum::<u64>() > 0, "no home's note carried a bill");
    let text = r.text();
    let bills: u64 = said.iter().sum();
    let line = text
        .lines()
        .find(|l| l.starts_with("homes' inputs from the town: "))
        .unwrap_or_else(|| panic!("{text}"));
    let share = format!("{:.1}%", 100.0 * r.homes.value as f64 / (r.homes.value + bills) as f64);
    assert!(line.contains(&format!("{share} of ")), "{line}");
    assert!(line.contains(&format!("{} in bills", edet_civitas::fmt_minor(bills))), "{line}");
    let line = text
        .lines()
        .find(|l| l.starts_with("the anchor's two directions: "))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(line.contains(&format!("sells {} to the homes", edet_civitas::fmt_minor(r.anchor_selling.value))));
    assert!(line.contains(&format!("buys {} from them", edet_civitas::fmt_minor(r.anchor_buying.value))));
    assert!(r.anchor_selling.trades > 0 && r.anchor_buying.trades > 0, "{line}");

    // No trade: the town sells the homes nothing. No bills: all of it.
    let mut idle = cfg.clone();
    idle.economy.buys_ppm = 0;
    idle.economy.sells_ppm = 0;
    let quiet = read(&idle, ticks, Days::Scheduled).expect("the readout");
    assert!(quiet.homes.value == 0 && quiet.homes_bills_by_term.iter().sum::<u64>() > 0);
    assert!(quiet.text().contains("homes' inputs from the town: 0.0% of "), "{}", quiet.text());
    let mut billless = cfg.clone();
    billless.economy.bills_monthly_minor = 0;
    billless.households.clear();
    let free = read(&billless, ticks, Days::Scheduled).expect("the readout");
    assert!(free.text().contains("homes' inputs from the town: 100.0% of "), "{}", free.text());

    // The dials move the two directions apart.
    let dialled = |buys: u64, sells: u64| {
        let mut c = cfg.clone();
        c.social.buys_from_anchor_ppm = Some(buys);
        c.social.sells_to_anchor_ppm = Some(sells);
        read(&c, ticks, Days::Seated).expect("the readout")
    };
    let (sells_inputs, buys_back) = (dialled(1_000_000, 0), dialled(0, 1_000_000));
    assert!(sells_inputs.anchor_selling.value > buys_back.anchor_selling.value);
    assert!(buys_back.anchor_buying.value > sells_inputs.anchor_buying.value);

    // A town holding nothing settles none of the anchor's purchases.
    let mut poor = cfg.clone();
    poor.households = cards
        .iter()
        .map(|c| (c.name.clone(), edet_civitas::config::Household { wealth_pct: 0, ..Default::default() }))
        .collect();
    poor.economy.wealth_min_months_of_bills_ppm = 0;
    poor.economy.income_monthly_minor = 0;
    poor.economy.bills_monthly_minor = 0;
    let p = read(&poor, ticks, Days::Seated).expect("the readout");
    assert!(p.anchor_buying.trades > 0 && p.anchor_buying.short == p.anchor_buying.trades, "{:?}", p.anchor_buying);
    assert!(p.text().contains("100.0% of what it buys by value its cash could not settle"), "{}", p.text());
}

/// A town whose administration, its anchor, is owed `ppm` of every home's
/// bill (`EconomyConfig::bills_to_anchor_ppm`), its anchor, a home of it that
/// holds an account, and the first tick that home's bill falls due, scouted
/// on a copy so the town itself has opened no day.
fn billed(ppm: u64) -> (edet_civitas::world::World, usize, usize, u64) {
    billed_where(ppm, &|p| p.member.is_some())
}

/// The same, the home the first person but the anchor that `pick` admits.
fn billed_where(
    ppm: u64,
    pick: &dyn Fn(&edet_civitas::world::Person) -> bool,
) -> (edet_civitas::world::World, usize, usize, u64) {
    use edet_civitas::world::{genesis, World};

    let mut cfg = config();
    cfg.economy.bills_to_anchor_ppm = ppm;
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let anchor = world.persons.iter().position(|p| p.anchor).expect("an anchor");
    let home = world
        .persons
        .iter()
        .position(|p| !p.anchor && pick(p))
        .expect("a home with an account");
    let mut scout = world.clone();
    let due = (1..=30u64)
        .find(|&t| {
            scout.open_tick(t, vec![home]);
            scout.persons[home].money.town_bill_due.is_some()
        })
        .expect("a monthly bill falls due within a month");
    (world, anchor, home, due)
}

/// Open the days before `due` with nobody living, and `due` with `schedule`.
fn open_to(world: &mut edet_civitas::world::World, due: u64, schedule: Vec<usize>) {
    for t in 1..due {
        world.open_tick(t, Vec::new());
    }
    world.open_tick(due, schedule);
}

/// **With no share owed to the administration, the town is the one every
/// earlier tape was lived in** (`EconomyConfig::bills_to_anchor_ppm`,
/// `Household::buys_ppm`): a manifest that names neither reads as zero and
/// the town's own threshold; over three hundred days of sixty households
/// every draw a household's day brings is the one it brings with a share on,
/// and every bill falls due on the same day for the same amount, the share
/// carved out of it; with none, no bill is owed to the administration, none
/// is written, and the readout says nothing of one.
///
/// Mutations that bite: owe the administration a share where the dial is
/// zero (`n.town_bill_due` set without `share > 0`); print the readout's
/// administration lines whatever the dial; split the anchor's own bill.
#[test]
fn with_no_share_owed_to_the_administration_the_town_is_the_one_every_earlier_tape_was_lived_in() {
    use edet_civitas::config::{deck, load_cards, EconomyConfig, Household};
    use edet_civitas::shortfall::{read, Days};
    use edet_civitas::world::economy::{Economy, PPM};
    use edet_civitas::world::social::Social;

    let cfg = config();
    let mut v = serde_json::to_value(&cfg.economy).expect("json");
    v.as_object_mut().expect("an object").remove("bills_to_anchor_ppm");
    let old: EconomyConfig = serde_json::from_value(v).expect("an economy without the dial reads");
    assert_eq!(old.bills_to_anchor_ppm, 0, "absent is zero");
    let h: Household = serde_json::from_value(serde_json::json!({})).expect("a household of nothing reads");
    assert_eq!(h.buys_ppm, None, "absent is the town's");

    let names: Vec<String> = deck(&load_cards(&cfg).expect("the deck loads"))
        .iter()
        .map(|c| c.name.clone())
        .cycle()
        .take(60)
        .collect();
    let social = Social::found(&cfg.social, 11, &names);
    let town = |ppm: u64| {
        let mut c = cfg.economy.clone();
        c.bills_to_anchor_ppm = ppm;
        let mut e = Economy::new(&c, 11);
        for i in 0..names.len() {
            e.open_purse(i, &Household::default());
        }
        e.anchor = Some(0);
        e
    };
    let (mut off, mut on) = (town(0), town(250_000));
    let mut billed = 0;
    for tick in 1..=300 {
        let (a, b) = (off.open_day(tick, &social, &cfg.social, &[]), on.open_day(tick, &social, &cfg.social, &[]));
        for (i, (x, y)) in a.iter().zip(&b).enumerate() {
            assert_eq!(
                (x.buy_from, x.sell_to, x.buy_terms, x.sell_terms, x.income, x.cut_began),
                (y.buy_from, y.sell_to, y.buy_terms, y.sell_terms, y.income, y.cut_began),
                "household {i}'s draws moved on day {tick}"
            );
            assert!(x.town_bill_due.is_none() && x.town_arrears_paid == 0, "{x:?}");
            let share = y.town_bill_due.map_or(0, |(anchor, amount)| {
                assert_eq!(anchor, 0);
                amount
            });
            assert_eq!(x.bill, y.bill + share, "household {i}'s bill on day {tick}");
            if i == 0 {
                assert_eq!(share, 0, "the administration owes itself nothing");
            } else {
                assert_eq!(share, (x.bill as u128 * 250_000 / PPM as u128) as u64, "the share of the bill");
            }
            billed += u64::from(share > 0);
        }
        assert_eq!((off.index_ppm, off.regime), (on.index_ppm, on.regime), "the weather moved");
    }
    assert!(billed > 500, "{billed} bills owed to the administration");

    let r = read(&cfg, 40, Days::Scheduled).expect("the readout");
    assert_eq!(r.town_bills, Default::default(), "no bill owed to the administration");
    assert!(r.homes_town_bills_by_term.iter().all(|&b| b == 0));
    let text = r.text();
    assert!(!text.contains("administration"), "{text}");
    let line = text
        .lines()
        .find(|l| l.starts_with("homes' inputs from the town: "))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(line.contains(" in bills; ") && !line.contains("outside the town;"), "{line}");
}

/// **A home's bill from the administration, on a day its person lives, is
/// on its note as a purchase from the anchor and, left off edet, paid to the
/// administration in cash when the day ends** (`EconomyConfig::bills_to_anchor_ppm`):
/// the share is the dial's of the bill drawn, the rest leaves the town at
/// once as a bill does with no share owed, the note names the administration
/// and what it is paid for, a hand payment to it that day is refused in the
/// bill's words, the home pays it and the anchor receives it, once, and both
/// are told.
///
/// Mutations that bite: leave the bills out of the day's settling; pay the
/// bill to nobody in `Economy::pay_bill`; drop the bill from `trades_of`;
/// refuse the hand payment in the trade's words whatever the note carries.
#[test]
fn a_home_s_bill_on_its_lived_day_is_on_its_note_and_paid_to_the_administration_in_cash() {
    use edet_civitas::acts::{Act, ActResult};
    use edet_civitas::prompt::{TOWN_BILL, UNRECORDED_BILL};
    use edet_civitas::world::economy::PPM;
    use edet_civitas::world::{BILL_SETTLES, TRADE_AND_BILL_SETTLE};

    let (mut world, anchor, home, due) = billed(400_000);
    open_to(&mut world, due, vec![home]);
    let (to, amount) = world.persons[home].money.town_bill_due.expect("the bill is on the note");
    assert_eq!(to, anchor);
    let purse = &world.economy.purses[home];
    let bill = (purse.bill_base as u128 * world.economy.index_ppm as u128 / PPM as u128) as u64;
    assert_eq!(amount, (bill as u128 * 400_000 / PPM as u128) as u64, "the administration's share");
    assert_eq!(world.persons[home].money.bill + amount, bill, "the rest of the bill left the town");
    assert!(world.bills.iter().all(|b| b.person != home), "nothing paid yet");
    // This day's bill alone, and the cash to pay it.
    let m = &mut world.persons[home].money;
    (m.buy_from, m.sell_to) = (None, None);
    m.town_sales.clear();
    world.economy.purses[home].cash = 1_000_000;
    let note = day_note(&world, home);
    let line = format!(
        "Your bill: {} is due today to the town administration, {}",
        edet_civitas::fmt_minor(amount),
        world.name_of(anchor)
    );
    assert!(note.contains(&line) && note.contains(TOWN_BILL) && note.contains(UNRECORDED_BILL), "{note}");
    assert!(note.contains(" outside the town fell due"), "{note}");

    // A hand payment to the administration is refused in the bill's words,
    // and in both where a trade with it is on the note too.
    let by_hand = [Act::PayCash { to: anchor, amount_minor: 100, note: String::new() }];
    let mut both = world.clone();
    both.persons[home].money.buy_from = Some((anchor, 1_234));
    let seen = both.seen_of(home);
    let paid = both.run_day(due, home, &by_hand, seen);
    assert!(matches!(paid.as_slice(), [ActResult::Rejected { reason }] if reason == TRADE_AND_BILL_SETTLE), "{paid:?}");
    let before = world.economy.purses[anchor].cash;
    let received = world.persons[anchor].money.bills_received;
    let seen = world.seen_of(home);
    let paid = world.run_day(due, home, &by_hand, seen);
    assert!(matches!(paid.as_slice(), [ActResult::Rejected { reason }] if reason == BILL_SETTLES), "{paid:?}");
    assert_eq!(world.economy.purses[home].cash, 1_000_000 - amount, "the home paid its bill");
    assert_eq!(world.economy.purses[anchor].cash, before + amount, "the administration was paid it");
    assert_eq!(world.economy.purses[home].arrears_to_anchor, 0);
    let b = world.bills.iter().find(|b| b.person == home).expect("the bill is written");
    assert!(b.on_note && !b.recorded && b.cash == amount && b.arrears == 0 && !b.cash_short, "{b:?}");
    assert!(world.settled.is_empty() && world.traded.is_empty(), "a bill is no drawn trade");
    let told = world.persons[home].news.join("\n");
    assert!(told.contains("in cash for your bill from the town administration"), "{told}");
    assert_eq!(world.persons[anchor].money.bills_received, received + amount, "the administration is told");
    let note = day_note(&world, anchor);
    assert!(note.contains("households paid you ") && note.contains(" in cash for the town's bills"), "{note}");

    // Settled once.
    let seen = world.seen_of(home);
    world.run_day(due, home, &[], seen);
    assert_eq!(world.economy.purses[home].cash, 1_000_000 - amount);
    assert_eq!(world.bills.iter().filter(|b| b.person == home).count(), 1);
}

/// **A home short of its bill owes the administration, and its income pays
/// it**, after what it owes outside the town (`Purse::arrears_to_anchor`):
/// what its cash holds is paid, the rest is owed and said on its note, and
/// the next income pays the bills owed outside first and then the
/// administration's, landing in the anchor's cash. Unlike a drawn trade, a
/// bill the home cannot pay is not simply not bought.
///
/// Mutations that bite: drop what cash cannot pay (`pay_bill` owing
/// nothing); income paying the administration first; income paying it into
/// nobody's cash.
#[test]
fn a_home_short_of_its_bill_owes_the_administration_and_its_income_pays_it() {
    use edet_civitas::config::Household;
    use edet_civitas::world::economy::Economy;
    use edet_civitas::world::social::Social;

    let (mut world, anchor, home, due) = billed(400_000);
    open_to(&mut world, due, vec![home]);
    let (_, amount) = world.persons[home].money.town_bill_due.expect("the bill is on the note");
    let m = &mut world.persons[home].money;
    (m.buy_from, m.sell_to) = (None, None);
    m.town_sales.clear();
    let held = amount / 4;
    world.economy.purses[home].cash = held;
    let before = world.economy.purses[anchor].cash;
    let seen = world.seen_of(home);
    world.run_day(due, home, &[], seen);
    let purse = &world.economy.purses[home];
    assert_eq!((purse.cash, purse.arrears_to_anchor), (0, amount - held), "what cash cannot pay is owed");
    assert_eq!(world.economy.purses[anchor].cash, before + held);
    let b = world.bills.iter().find(|b| b.person == home).expect("the bill is written");
    assert!(b.cash_short && b.cash == held && b.arrears == amount - held, "{b:?}");
    let told = world.persons[home].news.join("\n");
    assert!(told.contains("owe them the other"), "{told}");
    let note = day_note(&world, home);
    let owed = format!("{} of it to the town administration", edet_civitas::fmt_minor(amount - held));
    assert!(note.contains(&owed), "the note says what is owed to whom: {note}");

    // The order income pays them in, on a town of three whose anchor earns
    // and owes nothing: outside the town first, then the administration.
    let cfg = config();
    let mut e = Economy::new(&cfg.economy, 5);
    for i in 0..3 {
        e.open_purse(i, &Household::default());
    }
    e.anchor = Some(0);
    for p in &mut e.purses {
        p.bill_base = 0;
    }
    e.purses[0].income_base = 0;
    let income = e.purses[1].income_base;
    assert!(income > 0);
    e.purses[1].arrears = income / 2;
    e.purses[1].arrears_to_anchor = income;
    let social = Social::none();
    let mut news = Vec::new();
    for tick in 1..=30 {
        let cash = e.purses[0].cash;
        news = e.open_day(tick, &social, &cfg.social, &[]);
        if news[1].income > 0 {
            assert_eq!(e.purses[0].cash - cash, news[1].town_arrears_paid, "what reached the administration");
            break;
        }
    }
    let paid = news[1].income;
    assert!(paid > income / 2, "no pay day in a month, or one that pays nothing past the bills outside");
    assert_eq!(news[1].arrears_paid, income / 2, "what is owed outside is paid first");
    assert_eq!(news[1].town_arrears_paid, paid - income / 2, "then the administration");
    assert_eq!(e.purses[1].arrears_to_anchor, income - (paid - income / 2));
    assert_eq!(news[0].bills_received, news[1].town_arrears_paid, "the administration is told");
}

/// **On a day its person does not live, the bill is paid at once** to the
/// administration in cash, what cash cannot pay owed, and said on the home's
/// next note; a silent own day is such a day.
///
/// Mutations that bite: carry the bill on the note whatever the schedule;
/// let a silent day leave it on the note.
#[test]
fn a_home_s_bill_on_a_day_it_does_not_live_is_paid_at_once() {
    let (mut world, anchor, home, due) = billed(400_000);
    let mut silent = world.clone();
    for t in 1..due {
        world.open_tick(t, Vec::new());
    }
    world.economy.purses[home].cash = 1_000_000;
    let before = world.economy.purses[anchor].cash;
    world.open_tick(due, Vec::new());
    let m = &world.persons[home].money;
    assert!(m.town_bill_due.is_none(), "nothing waits on a note nobody opens");
    let b = world.bills.iter().find(|b| b.person == home).expect("the bill is paid at once");
    assert!(!b.on_note && !b.recorded && b.cash == b.amount && b.arrears == 0, "{b:?}");
    assert_eq!(m.town_bill, b.amount, "and said on the next note");
    assert!(world.economy.purses[anchor].cash >= before + b.amount, "the administration was paid");
    world.schedule = vec![home];
    let note = day_note(&world, home);
    let line = format!(
        "your bill from the town administration of {} fell due on a day you did not use your wallet",
        edet_civitas::fmt_minor(b.amount)
    );
    assert!(note.contains(&line), "{note}");
    assert!(!note.contains("Your bill: "), "{note}");

    // A silent own day: on the note at the opening, paid at once when the
    // day is spent in silence, and owed where the cash is short.
    open_to(&mut silent, due, vec![home]);
    let (_, amount) = silent.persons[home].money.town_bill_due.expect("the bill is on the note");
    silent.economy.purses[home].cash = 0;
    silent.silent_day(due, home, "the endpoint refused");
    assert!(silent.persons[home].money.town_bill_due.is_none());
    let b = silent
        .bills
        .iter()
        .find(|b| b.person == home)
        .expect("the bill is paid at once");
    assert!(!b.on_note && b.cash == 0 && b.arrears == amount, "{b:?}");
    assert_eq!(silent.economy.purses[home].arrears_to_anchor, amount);
    assert_eq!(silent.persons[home].money.town_bill_short, amount);
}

/// **A bill recorded on edet is not also paid in cash**: an offer to buy
/// exactly the bill from the administration records it, nothing moves in
/// cash, the sale the administration's signature completes books it
/// (`Sale::bill`); an offer of another amount records the day's drawn trade
/// with it and leaves the bill to cash; and a bill whose every offer is
/// declined before the day closes is paid in cash then.
///
/// Mutations that bite: never read a purchase of the bill's amount as the
/// bill (`recorded_by`); never mark the completing sale; leave declined
/// bills out of `settle_declined`.
#[test]
fn a_bill_recorded_on_edet_is_not_also_paid_in_cash() {
    use edet_civitas::acts::{Act, ActResult};
    use edet_civitas::tools::Day;
    use edet_civitas::world::World;
    use serde_json::json;

    let (base, anchor, home, due) = billed(400_000);
    let errors = std::collections::BTreeMap::new();
    let offer = |w: &World, amount: u64| {
        let member = w.persons[anchor].member.expect("the anchor's account").to_string();
        let mut day = Day::new(w, &errors, home, due);
        let input = json!({ "counterparty": member, "you_are": "buyer", "amount": edet_civitas::fmt_minor(amount), "days": 30 });
        let a = day.call("offer_sale", &input);
        assert!(!a.is_error, "{}", a.text);
        day.acts.clone()
    };
    let prepare = |w: &mut World| {
        open_to(w, due, vec![home]);
        let m = &mut w.persons[home].money;
        (m.buy_from, m.sell_to) = (Some((anchor, 1_234)), None);
        m.town_sales.clear();
        w.economy.purses[home].cash = 1_000_000;
        w.persons[home].money.town_bill_due.expect("the bill is on the note").1
    };
    let opened = |results: &[ActResult]| match results {
        [ActResult::Opened { digest }] => digest.clone(),
        other => panic!("{other:?}"),
    };

    // Exactly the bill: recorded, nothing in cash for it, and the drawn
    // purchase from the administration still paid in cash.
    let mut world = base.clone();
    let amount = prepare(&mut world);
    assert_ne!(amount, 1_234);
    let before = world.economy.purses[anchor].cash;
    let acts = offer(&world, amount);
    let seen = world.seen_of(home);
    let digest = opened(&world.run_day(due, home, &acts, seen));
    let b = world.bills.iter().find(|b| b.person == home).expect("the bill is written");
    assert!(b.recorded && b.cash == 0 && b.arrears == 0 && b.refs == vec![digest.clone()], "{b:?}");
    assert_eq!(world.economy.purses[home].cash, 1_000_000 - 1_234, "only the drawn purchase in cash");
    assert_eq!(world.economy.purses[anchor].cash, before + 1_234);
    assert!(matches!(world.traded.as_slice(), [t] if !t.recorded && t.seller == anchor), "{:?}", world.traded);
    assert_eq!(world.economy.purses[home].arrears_to_anchor, 0, "a bill on edet is owed on edet");
    let seen = world.seen_of(anchor);
    let signed = world.run_day(due, anchor, &[Act::Sign { digest }], seen);
    let tx = match signed.as_slice() {
        [ActResult::Applied { tx_id, .. }] => tx_id.clone(),
        other => panic!("the administration's signature: {other:?}"),
    };
    let sale = world.sales.iter().find(|s| s.tx_id == tx).expect("the sale");
    assert_eq!((sale.bill, sale.buyer, sale.seller, sale.amount), (Some(due), home, anchor, amount), "{sale:?}");

    // Another amount: the drawn purchase is recorded and the bill is paid in
    // cash.
    let mut world = base.clone();
    let amount = prepare(&mut world);
    let acts = offer(&world, 1_234);
    let seen = world.seen_of(home);
    world.run_day(due, home, &acts, seen);
    let b = world.bills.iter().find(|b| b.person == home).expect("the bill is written");
    assert!(!b.recorded && b.cash == amount, "{b:?}");
    assert!(matches!(world.traded.as_slice(), [t] if t.recorded), "{:?}", world.traded);
    assert_eq!(world.economy.purses[home].cash, 1_000_000 - amount);

    // Declined before the day closes: paid in cash at the close.
    let mut world = base.clone();
    let amount = prepare(&mut world);
    let acts = offer(&world, amount);
    let seen = world.seen_of(home);
    let digest = opened(&world.run_day(due, home, &acts, seen));
    let held = world.economy.purses[home].cash;
    let seen = world.seen_of(anchor);
    world.run_day(due, anchor, &[Act::Decline { digest }], seen);
    world.close_tick();
    let b = world.bills.iter().find(|b| b.person == home).expect("the bill is written");
    assert!(b.recorded && b.declined && b.cash == amount, "{b:?}");
    assert_eq!(world.economy.purses[home].cash, held - amount);
    let told = world.persons[home].news.join("\n");
    assert!(told.contains(edet_civitas::world::DECLINED_SO), "{told}");
}

/// **A household's own chance of a purchase** (`Household::buys_ppm`): the
/// same coin held to its threshold. Absent, or at the town's own value, it
/// is the town's world exactly; at zero that household buys nothing, and a
/// low one buys less; every other household's draws, the weather and the
/// anchor's coins stay what they were. What moves is that household's own
/// stream after its first coin the two thresholds read apart: the draws
/// that size a purchase are skipped where none is drawn.
///
/// Mutations that bite: hold the coin to the town's threshold whatever the
/// household says; draw a coin of its own for the household's threshold.
#[test]
fn a_household_s_own_chance_of_a_purchase_moves_its_own_purchases_and_no_other_draw() {
    use edet_civitas::config::{deck, load_cards, Household};
    use edet_civitas::world::economy::{CashNews, Economy};
    use edet_civitas::world::social::Social;

    let mut cfg = config();
    cfg.social.anchor_ppm = 300_000;
    let names: Vec<String> = deck(&load_cards(&cfg).expect("the deck loads"))
        .iter()
        .map(|c| c.name.clone())
        .cycle()
        .take(40)
        .collect();
    let social = Social::found(&cfg.social, 11, &names);
    let (who, town) = (7usize, cfg.economy.buys_ppm);
    let lived = |buys: Option<u64>| {
        let mut e = Economy::new(&cfg.economy, 11);
        for i in 0..names.len() {
            let h = Household { buys_ppm: buys.filter(|_| i == who), ..Default::default() };
            e.open_purse(i, &h);
        }
        e.anchor = Some(0);
        (1..=300)
            .map(|tick| e.open_day(tick, &social, &cfg.social, &[]))
            .collect::<Vec<_>>()
    };
    let (base, same, none, low) = (lived(None), lived(Some(town)), lived(Some(0)), lived(Some(town / 10)));
    assert_eq!(format!("{base:?}"), format!("{same:?}"), "the town's own threshold is the town's world");
    let buys = |days: &[Vec<CashNews>]| days.iter().filter(|n| n[who].buy_from.is_some()).count();
    assert_eq!(buys(&none), 0, "at zero it buys nothing");
    assert!(buys(&base) > 60 && buys(&low) * 4 < buys(&base), "{} against {}", buys(&low), buys(&base));
    for (tick, (b, l)) in base.iter().zip(&low).enumerate() {
        for (i, (x, y)) in b.iter().zip(l).enumerate().filter(|(i, _)| *i != who) {
            assert_eq!(format!("{x:?}"), format!("{y:?}"), "household {i} moved on day {}", tick + 1);
        }
    }
    let mut bad = cfg.clone();
    bad.model.model = "m".into();
    assert!(bad.check().is_ok());
    bad.households
        .insert("retiree".into(), Household { buys_ppm: Some(1_000_001), ..Default::default() });
    assert!(bad.check().is_err());
}

/// **The readout names the administration's bills apart from the drawn
/// trades** (`shortfall`): every one written and their value, those cash
/// could not pay whole and what they left owed, those on a lived day's note,
/// and what is owed at the end; and in what the homes pay for, the
/// administration's share of the bills their notes carried counted as a
/// purchase from the town. A town holding nothing and earning nothing pays
/// none of them and owes all of it; a share is refused past the whole bill,
/// with no administration, or with nothing settling a note's bill.
///
/// Mutations that bite: count the administration's share among the bills
/// that leave the town; count what a short bill left owed as its whole
/// amount; leave the at-once bills out of the count.
#[test]
fn the_readout_names_the_administration_s_bills_apart_from_the_drawn_trades() {
    use edet_civitas::shortfall::{read, Days};
    use edet_civitas::world::{genesis, schedule, World};

    let mut cfg = config();
    cfg.economy.bills_to_anchor_ppm = 500_000;
    let ticks = 60;
    let r = read(&cfg, ticks, Days::Scheduled).expect("the readout");

    // Recounted off the town lived the same way.
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut w = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let anchor = w.persons.iter().position(|p| p.anchor).expect("an anchor");
    let (mut count, mut value, mut on_notes, mut short, mut unpaid, mut carried) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    for tick in 1..=ticks {
        let living = schedule::today(&w, tick);
        w.open_tick(tick, living.clone());
        for &p in &living {
            if p != anchor {
                let m = &w.persons[p].money;
                carried += m.town_bill + m.town_bill_due.map_or(0, |(_, a)| a);
            }
            let seen = w.seen_of(p);
            w.run_day(tick, p, &[], seen);
        }
        for b in &w.bills {
            assert_ne!(b.person, anchor, "the administration owes itself nothing");
            count += 1;
            value += b.amount;
            on_notes += u64::from(b.on_note);
            short += u64::from(b.arrears > 0);
            unpaid += b.arrears;
            assert_eq!(b.cash + b.arrears, b.amount, "{b:?}");
        }
        w.close_tick();
    }
    let t = &r.town_bills;
    assert_eq!((t.bills, t.value, t.on_notes, t.short, t.unpaid), (count, value, on_notes, short, unpaid), "{t:?}");
    assert!(t.on_notes > 0 && t.on_notes < t.bills, "some on a lived note and some at once: {t:?}");
    assert!(t.unpaid < t.value, "{t:?}");
    assert_eq!(r.homes_town_bills_by_term.iter().sum::<u64>(), carried);
    let text = r.text();
    let line = text
        .lines()
        .find(|l| l.starts_with("  bills to the administration: "))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(line.contains(&format!("{} bill(s), {}", t.bills, edet_civitas::fmt_minor(t.value))), "{line}");
    let line = text
        .lines()
        .find(|l| l.starts_with("homes' inputs from the town: "))
        .unwrap_or_else(|| panic!("{text}"));
    let bills: u64 = r.homes_bills_by_term.iter().sum();
    let bought = r.homes.value + carried;
    let share = format!("{:.1}%", 100.0 * bought as f64 / (bought + bills) as f64);
    assert!(line.starts_with(&format!("homes' inputs from the town: {share} of ")), "{line}");
    assert!(line.contains(&format!("{} of it the administration's bills", edet_civitas::fmt_minor(carried))), "{line}");
    assert!(line.contains(&format!("{} in bills outside the town", edet_civitas::fmt_minor(bills))), "{line}");

    // Holding nothing and earning nothing, every bill is owed whole.
    let mut poor = cfg.clone();
    poor.households = cards
        .iter()
        .map(|c| (c.name.clone(), edet_civitas::config::Household { wealth_pct: 0, ..Default::default() }))
        .collect();
    poor.economy.wealth_min_months_of_bills_ppm = 0;
    poor.economy.income_monthly_minor = 0;
    poor.economy.bills_max_of_income_ppm = 0;
    let p = read(&poor, ticks, Days::Scheduled).expect("the readout").town_bills;
    assert!(p.bills > 0 && p.short == p.bills && p.unpaid == p.value && p.owed_at_end == p.value, "{p:?}");

    let mut bad = cfg.clone();
    bad.model.model = "m".into();
    assert!(bad.check().is_ok());
    bad.economy.bills_to_anchor_ppm = 1_000_001;
    assert!(bad.check().is_err(), "more than the whole bill");
    bad.economy.bills_to_anchor_ppm = 500_000;
    bad.economy.settle_unrecorded = false;
    assert!(bad.check().is_err(), "nothing settles a note's bill");
    bad.economy.settle_unrecorded = true;
    bad.anchor = false;
    assert!(bad.check().is_err(), "no administration");
}

/// Record `home`'s bill of tick `due` on edet with `offers` offers of exactly
/// its amount, on its own day, nothing else on its note but a purchase from
/// the administration for each offer after the first; then hold its income
/// and its bills at nothing, so its cash moves only as the bill is paid. The
/// digests opened, and the bill's amount.
fn record_bill(
    world: &mut edet_civitas::world::World,
    anchor: usize,
    home: usize,
    due: u64,
    offers: usize,
) -> (Vec<String>, u64) {
    use edet_civitas::acts::ActResult;
    use edet_civitas::tools::Day;
    use serde_json::json;

    open_to(world, due, vec![home]);
    let m = &mut world.persons[home].money;
    (m.buy_from, m.sell_to) = (None, None);
    m.town_sales.clear();
    world.economy.purses[home].cash = 1_000_000;
    let amount = world.persons[home].money.town_bill_due.expect("the bill is on the note").1;
    // An offer of the bill's amount after the first is a purchase like any
    // other (`World::recorded_by`), and a sale on edet a trade of the day: the
    // note carries one from the administration for each.
    if offers > 1 {
        world.persons[home].money.buy_from = Some((anchor, amount * (offers as u64 - 1)));
    }
    let errors = std::collections::BTreeMap::new();
    let member = world.persons[anchor].member.expect("the anchor's account").to_string();
    let mut day = Day::new(world, &errors, home, due);
    for _ in 0..offers {
        let input = json!({ "counterparty": member, "you_are": "buyer", "amount": edet_civitas::fmt_minor(amount), "days": 30 });
        let a = day.call("offer_sale", &input);
        assert!(!a.is_error, "{}", a.text);
    }
    let acts = day.acts.clone();
    let seen = world.seen_of(home);
    let digests: Vec<String> = world
        .run_day(due, home, &acts, seen)
        .into_iter()
        .map(|r| match r {
            ActResult::Opened { digest } => digest,
            other => panic!("{other:?}"),
        })
        .collect();
    let b = world.bills.iter().find(|b| b.person == home).expect("the bill is written");
    assert!(b.recorded && b.cash == 0 && b.arrears == 0, "{b:?}");
    let p = &mut world.economy.purses[home];
    (p.income_base, p.bill_base) = (0, 0);
    (digests, amount)
}

/// **A bill whose offer lapses is paid in cash on the day its window
/// closes** (`World::settle_unbooked`), at that day's opening, as one never
/// recorded is, and written on that day (`Unbooked::Lapsed`, its own `day`);
/// nothing before, and once: a signature after the window is refused by the
/// ledger and pays nothing again.
///
/// Mutations that bite: no sweep at the opening; a sweep that never reads
/// the window; a sweep that pays an open bill without closing it.
#[test]
fn a_bill_whose_offer_lapses_is_paid_in_cash_the_day_its_window_closes() {
    use edet_civitas::acts::{Act, ActResult};
    use edet_civitas::world::Unbooked;

    let (mut world, anchor, home, due) = billed(400_000);
    let (digests, amount) = record_bill(&mut world, anchor, home, due, 1);
    let digest = digests[0].clone();
    let open = *world.open_bills.get(&digest).expect("open on the bill");
    assert_eq!((open.person, open.anchor, open.amount, open.day), (home, anchor, amount, due));
    world.close_tick();
    let lapse = open.not_after_epoch + 1 - world.genesis_epoch;
    let held = world.economy.purses[home].cash;
    for t in due + 1..lapse {
        world.open_tick(t, Vec::new());
        assert!(world.bills.iter().all(|b| b.unbooked.is_none()), "paid on day {t}, inside its window");
        world.close_tick();
    }
    assert_eq!(world.economy.purses[home].cash, held, "nothing paid inside the window");
    world.open_tick(lapse, Vec::new());
    let b = world
        .bills
        .iter()
        .find(|b| b.unbooked.is_some())
        .expect("paid the day its window closed");
    assert_eq!((b.unbooked, b.day, b.person, b.anchor), (Some(Unbooked::Lapsed), due, home, anchor), "{b:?}");
    assert_eq!((b.cash, b.arrears, b.refs.clone()), (amount, 0, vec![digest.clone()]), "{b:?}");
    assert_eq!(world.economy.purses[home].cash, held - amount, "paid in cash to the administration");
    assert!(world.open_bills.is_empty());
    let told = world.persons[home].news.join("\n");
    assert!(told.contains("was not signed before its window closed, so you paid"), "{told}");

    let seen = world.seen_of(anchor);
    let late = world.run_day(lapse, anchor, &[Act::Sign { digest }], seen);
    assert!(matches!(late.as_slice(), [ActResult::Refused { .. }]), "past its window: {late:?}");
    world.close_tick();
    for t in lapse + 1..lapse + 3 {
        world.open_tick(t, Vec::new());
        assert!(world.bills.iter().all(|b| b.unbooked.is_none()), "paid again on day {t}");
        world.close_tick();
    }
    assert_eq!(world.economy.purses[home].cash, held - amount, "paid once");
}

/// **A bill whose offer is declined on a later day is paid in cash when that
/// day closes** (`Unbooked::Closed`), as one declined the day it was recorded
/// is paid at its own close, and once.
///
/// Mutations that bite: no sweep at the close; a sweep that reads only the
/// window.
#[test]
fn a_bill_whose_offer_is_declined_on_a_later_day_is_paid_in_cash_at_that_close() {
    use edet_civitas::acts::{Act, ActResult};
    use edet_civitas::world::Unbooked;

    let (mut world, anchor, home, due) = billed(400_000);
    let (digests, amount) = record_bill(&mut world, anchor, home, due, 1);
    world.close_tick();
    assert!(world.bills.iter().all(|b| b.unbooked.is_none()), "an offer waiting is no unbooked bill");
    let held = world.economy.purses[home].cash;
    world.open_tick(due + 1, Vec::new());
    let seen = world.seen_of(anchor);
    let r = world.run_day(due + 1, anchor, &[Act::Decline { digest: digests[0].clone() }], seen);
    assert!(matches!(r.as_slice(), [ActResult::Declined { .. }]), "{r:?}");
    assert_eq!(world.economy.purses[home].cash, held, "nothing until the day closes");
    world.close_tick();
    let b = world.bills.iter().find(|b| b.unbooked.is_some()).expect("paid at the close");
    assert_eq!((b.unbooked, b.day, b.cash, b.arrears), (Some(Unbooked::Closed), due, amount, 0), "{b:?}");
    assert_eq!(world.economy.purses[home].cash, held - amount);
    let told = world.persons[home].news.join("\n");
    assert!(told.contains("was declined or refused, so you paid"), "{told}");
    for t in due + 2..due + 4 {
        world.open_tick(t, Vec::new());
        assert!(world.bills.iter().all(|b| b.unbooked.is_none()), "paid again on day {t}");
        world.close_tick();
    }
    assert_eq!(world.economy.purses[home].cash, held - amount, "paid once");
}

/// **A bill whose sale the ledger refuses is paid in cash when that day
/// closes**: the home leaves the ledger before the administration signs, the
/// signature completes the offer into a sale the ledger refuses, the offer is
/// out of the pool with nothing booked (`Unbooked::Closed`), and the bill is
/// paid in cash, what cash cannot pay owed.
///
/// Mutation that bites: a sweep that reads only the window.
#[test]
fn a_bill_whose_sale_the_ledger_refuses_is_paid_in_cash_at_that_close() {
    use edet_civitas::acts::{Act, ActResult, Ask};
    use edet_civitas::world::Unbooked;

    let (mut world, anchor, home, due) = billed_where(400_000, &|p| p.member.is_some() && !p.founder);
    let (digests, amount) = record_bill(&mut world, anchor, home, due, 1);
    world.close_tick();
    world.open_tick(due + 1, Vec::new());
    let seen = world.seen_of(home);
    let exit = world.run_day(due + 1, home, &[Act::Solo { ask: Ask::Exit }], seen);
    assert!(matches!(exit.as_slice(), [ActResult::Applied { .. }]), "the home asks to leave: {exit:?}");
    // The wait, which the fixture lets fall due at once, and the second act.
    let member = world.persons[home].member.expect("a member");
    let epoch = world.st().epoch;
    world.d.0.st.members.get_mut(&member).expect("the home").exit_at = Some(epoch);
    let seen = world.seen_of(home);
    let exit = world.run_day(due + 1, home, &[Act::Solo { ask: Ask::Exit }], seen);
    assert!(matches!(exit.as_slice(), [ActResult::Applied { .. }]), "the home leaves the ledger: {exit:?}");
    world.economy.purses[home].cash = amount / 2;
    let seen = world.seen_of(anchor);
    let r = world.run_day(due + 1, anchor, &[Act::Sign { digest: digests[0].clone() }], seen);
    assert!(matches!(r.as_slice(), [ActResult::Refused { .. }]), "the ledger refuses the sale: {r:?}");
    assert!(world.sales.iter().all(|s| s.bill.is_none()), "nothing booked");
    world.close_tick();
    let b = world.bills.iter().find(|b| b.unbooked.is_some()).expect("paid at the close");
    assert_eq!((b.unbooked, b.day), (Some(Unbooked::Closed), due), "{b:?}");
    assert_eq!((b.cash, b.arrears, b.cash_short), (amount / 2, amount - amount / 2, true), "{b:?}");
    let p = &world.economy.purses[home];
    assert_eq!((p.cash, p.arrears_to_anchor), (0, amount - amount / 2), "what cash cannot pay is owed");
    assert!(world.open_bills.is_empty());
}

/// **A bill is never paid twice**: one booked on edet is out of the open
/// bills (`World::open_bills`) as its sale books it, so its offer leaving the
/// pool pays nothing in cash, then or after its window; and of two offers of
/// the bill's amount the first records it and the second is a purchase like
/// any other, so the two signed book it once. An offer of the bill is of
/// exactly its amount, a second of it with no purchase on the note is
/// refused as no trade of the day (`Day::act`), and with one of that amount,
/// a third.
///
/// Mutations that bite: book the bill and leave its offer open on it; record
/// the bill by every offer of its amount; let the tool's check count the
/// bill as recorded by no act, or by every act of its amount.
#[test]
fn a_bill_is_never_paid_twice() {
    use edet_civitas::acts::{Act, ActResult};
    use edet_civitas::tools::Day;
    use serde_json::json;

    let (base, anchor, home, due) = billed(400_000);
    let mut world = base.clone();
    open_to(&mut world, due, vec![home]);
    let m = &mut world.persons[home].money;
    (m.buy_from, m.sell_to) = (None, None);
    m.town_sales.clear();
    let amount = world.persons[home].money.town_bill_due.expect("the bill is on the note").1;
    let member = world.persons[anchor].member.expect("the anchor's account").to_string();
    let errors = std::collections::BTreeMap::new();
    let mut day = Day::new(&world, &errors, home, due);
    let offer = |day: &mut Day, minor: u64| {
        let input =
            json!({ "counterparty": member, "you_are": "buyer", "amount": edet_civitas::fmt_minor(minor), "days": 30 });
        day.call("offer_sale", &input)
    };
    let half = offer(&mut day, amount / 2);
    assert!(half.is_error && half.text.contains("an offer records it for exactly that"), "{}", half.text);
    let whole = offer(&mut day, amount);
    assert!(!whole.is_error, "{}", whole.text);
    let again = offer(&mut day, amount);
    assert!(
        again.is_error && again.text.contains("already put your bill from the town administration"),
        "{}",
        again.text
    );
    world.persons[home].money.buy_from = Some((anchor, amount));
    let mut day = Day::new(&world, &errors, home, due);
    for _ in 0..2 {
        let a = offer(&mut day, amount);
        assert!(!a.is_error, "{}", a.text);
    }
    let third = offer(&mut day, amount);
    assert!(third.is_error && third.text.contains("already put all of it on edet"), "{}", third.text);

    let (base, anchor, home, due) = billed(400_000);
    let mut world = base.clone();
    let (digests, amount) = record_bill(&mut world, anchor, home, due, 1);
    let held = world.economy.purses[home].cash;
    let seen = world.seen_of(anchor);
    let signed = world.run_day(due, anchor, &[Act::Sign { digest: digests[0].clone() }], seen);
    assert!(matches!(signed.as_slice(), [ActResult::Applied { .. }]), "{signed:?}");
    assert!(matches!(world.sales.as_slice(), [s] if s.bill == Some(due) && s.amount == amount), "{:?}", world.sales);
    world.close_tick();
    let mut paid_in_cash = world.bills.iter().filter(|b| b.unbooked.is_some()).count();
    for t in due + 1..=due + 32 {
        world.open_tick(t, Vec::new());
        paid_in_cash += world.bills.iter().filter(|b| b.unbooked.is_some()).count();
        world.close_tick();
    }
    assert_eq!(paid_in_cash, 0, "a booked bill paid in cash too");
    assert_eq!(world.economy.purses[home].cash, held, "booked on edet and never in cash");
    assert!(world.open_bills.is_empty(), "booked, it is open on nothing");

    let mut world = base.clone();
    let (digests, amount) = record_bill(&mut world, anchor, home, due, 2);
    assert_eq!(digests.len(), 2);
    assert_ne!(digests[0], digests[1]);
    assert_eq!(world.open_bills.keys().cloned().collect::<Vec<_>>(), vec![digests[0].clone()], "the first records it");
    let b = world.bills.iter().find(|b| b.person == home).expect("the bill");
    assert_eq!(b.refs, vec![digests[0].clone()]);
    let seen = world.seen_of(anchor);
    let acts: Vec<Act> = digests.iter().map(|d| Act::Sign { digest: d.clone() }).collect();
    let signed = world.run_day(due, anchor, &acts, seen);
    assert!(signed.iter().all(|r| matches!(r, ActResult::Applied { .. })), "{signed:?}");
    let booked: Vec<_> = world.sales.iter().filter(|s| s.bill == Some(due)).collect();
    assert!(matches!(booked.as_slice(), [s] if s.amount == amount), "{:?}", world.sales);
    world.close_tick();
    assert!(world.bills.iter().all(|b| b.unbooked.is_none()));
}

/// **An offer of the bill nobody can bond says the bill is paid in cash, and
/// owed**: where the bond would refuse it, the home is told its bill is paid
/// to the administration when its day ends and what its cash cannot pay it
/// owes, never that a trade is.
///
/// Mutation that bites: the trade's words whatever the offer records.
#[test]
fn an_offer_of_the_bill_nobody_can_bond_says_the_bill_is_paid_and_owed() {
    use edet_civitas::tools::Day;
    use serde_json::json;

    let (mut world, anchor, home, due) = billed_where(400_000, &|p| p.member.is_some() && !p.founder);
    open_to(&mut world, due, vec![home]);
    let m = &mut world.persons[home].money;
    (m.buy_from, m.sell_to) = (None, None);
    m.town_sales.clear();
    world.d.0.st.params.bond_free_allowance = 0;
    let id = world.persons[anchor].member.expect("the anchor's account");
    world.d.0.st.forfeit_reserve.insert(id, u64::MAX / 4);
    let amount = world.persons[home].money.town_bill_due.expect("the bill").1;
    let errors = std::collections::BTreeMap::new();
    let mut day = Day::new(&world, &errors, home, due);
    let input = json!({ "counterparty": id.to_string(), "you_are": "buyer", "amount": edet_civitas::fmt_minor(amount), "days": 30 });
    let r = day.call("offer_sale", &input);
    assert!(r.is_error && r.text.contains("ET-BND-"), "{}", r.text);
    assert!(
        r.text
            .contains("today's bill from the town administration is paid to them in cash"),
        "{}",
        r.text
    );
    assert!(!r.text.contains("today's trade with them"), "{}", r.text);
}

/// A town whose deck holds a cash supplier beside its anchor
/// (`Card::supplier`), a share `services_ppm` of its purchases services.
fn supplied(services_ppm: u64) -> (edet_civitas::world::World, RunConfig) {
    supplied_with(services_ppm, Vec::new())
}

fn supplied_with(
    services_ppm: u64,
    kinds: Vec<edet_civitas::config::ServiceKind>,
) -> (edet_civitas::world::World, RunConfig) {
    supplied_by(services_ppm, kinds, |_| {})
}

/// A supplied town whose configuration `adjust` changes before it is founded.
fn supplied_by(
    services_ppm: u64,
    kinds: Vec<edet_civitas::config::ServiceKind>,
    adjust: impl FnOnce(&mut RunConfig),
) -> (edet_civitas::world::World, RunConfig) {
    use edet_civitas::config::{load_cards, Card};
    use edet_civitas::world::{genesis, World};

    let mut cfg = config();
    let mut cards = load_cards(&cfg).expect("the deck loads");
    cards.push(Card {
        name: "town administration".into(),
        card: "You run the town's services and take cash for them.".into(),
        anchor: false,
        supplier: true,
    });
    static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("edet-civitas-supplied-{}-{call}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a temporary directory");
    let path = dir.join("cards.json");
    std::fs::write(&path, serde_json::to_string(&cards).expect("json")).expect("the deck is written");
    cfg.cards_path = path.to_string_lossy().into_owned();
    cfg.social.services_ppm = services_ppm;
    cfg.social.service_kinds = kinds;
    adjust(&mut cfg);
    let cards = load_cards(&cfg).expect("the deck with a supplier loads");
    cfg.check_supplier(true).expect("a town with somebody outside the ledger");
    let world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    (world, cfg)
}

/// **The supplier is the first person outside the ledger, there from the
/// first day, and the administration the bills are owed to**: it plays the
/// supplier's card, nobody else is dealt it, it holds no account, and a
/// home's share of its bill names it, not the anchor. A town with nobody
/// outside the ledger, or services and no supplier, is refused.
///
/// Mutations that bite: deal the supplier from the deck; owe the bill to the
/// anchor (`Economy::administration` as `self.anchor`); seat the supplier at
/// the founding (`uses_edet` without `!is_supplier`).
#[test]
fn the_supplier_is_the_first_person_outside_the_ledger_and_the_bills_are_owed_to_it() {
    let (world, cfg) = supplied(0);
    let at = edet_civitas::world::supplier_index(&cfg);
    assert_eq!(at, 6, "the first person after the six with an account");
    let s = &world.persons[at];
    assert!(s.supplier && s.member.is_none() && !s.founder && s.joined_tick == 0, "{s:?}");
    assert_eq!(s.card_name, "town administration");
    assert_eq!(world.persons.iter().filter(|p| p.card_name == "town administration").count(), 1, "dealt once");
    assert_eq!(world.economy.supplier, Some(at));
    assert_eq!(world.economy.administration(), Some(at));

    let mut cfg2 = cfg.clone();
    cfg2.economy.bills_to_anchor_ppm = 400_000;
    let cards = edet_civitas::config::load_cards(&cfg2).expect("the deck loads");
    let mut w = edet_civitas::world::World::found(&cfg2, &edet_civitas::world::genesis(&cfg2, &cards)).expect("found");
    let home = 4;
    let due = (1..=30u64)
        .find(|&t| {
            w.open_tick(t, vec![home]);
            w.persons[home].money.town_bill_due.is_some()
        })
        .expect("a monthly bill falls due within a month");
    assert_eq!(w.persons[home].money.town_bill_due.map(|(a, _)| a), Some(at), "day {due}: owed to the supplier");

    let mut none_outside = cfg.clone();
    none_outside.adopters_at_genesis = None;
    assert!(none_outside.check_supplier(true).is_err(), "nobody outside the ledger to play it");
    let mut no_supplier = config();
    no_supplier.social.services_ppm = 1;
    assert!(no_supplier.check_supplier(false).is_err(), "services with nobody to supply them for cash");
    assert!(config().check_supplier(false).is_ok());
}

/// **A service is the anchor's where the home records it on edet, and the
/// supplier's in cash otherwise** (`SocialConfig::services_ppm`): the note
/// names both by what they are; recorded, no cash moves and the trade is the
/// anchor's; unrecorded, the home pays the supplier; recorded and every offer
/// declined, the home pays the supplier when the day is over.
///
/// Mutations that bite: settle an unrecorded service with the anchor
/// (`t.or.unwrap_or(t.seller)` as `t.seller`); settle a declined one with the
/// anchor (`settle_declined` without `t.or`); leave the supplier off the note.
#[test]
fn a_service_is_the_anchor_s_on_edet_and_the_supplier_s_in_cash() {
    use edet_civitas::acts::{Act, ActResult};
    use edet_civitas::tools::Day;
    use serde_json::json;

    let (base, cfg) = supplied(1_000_000);
    let (anchor, supplier, home) = (0, edet_civitas::world::supplier_index(&cfg), 4);
    let prepare = |world: &mut edet_civitas::world::World| {
        world.open_tick(1, vec![home]);
        let m = &mut world.persons[home].money;
        (m.buy_from, m.buy_or, m.sell_to, m.town_bill_due) = (Some((anchor, 3_000)), Some(supplier), None, None);
        m.town_sales.clear();
        for i in [anchor, supplier, home] {
            world.economy.purses[i].cash = 100_000;
        }
    };

    // Nobody records it: the home buys it from the supplier in cash.
    let mut world = base.clone();
    prepare(&mut world);
    let note = day_note(&world, home);
    assert!(note.contains("you need 30.00 of a service today, which the town administration"), "{note}");
    assert!(note.contains(&world.name_of(supplier)) && note.contains(&world.name_of(anchor)), "{note}");
    assert!(note.contains("supplies for cash") && note.contains("supplies on edet"), "{note}");
    let seen = world.seen_of(home);
    world.run_day(1, home, &[], seen);
    let cash = |w: &edet_civitas::world::World, i: usize| w.economy.purses[i].cash;
    assert_eq!((cash(&world, home), cash(&world, supplier), cash(&world, anchor)), (97_000, 103_000, 100_000));
    assert!(matches!(world.traded.as_slice(), [t] if !t.recorded && t.seller == supplier && t.or == Some(supplier)));

    // Recorded on edet with the anchor: no cash moves, the trade is the anchor's.
    let mut world = base.clone();
    prepare(&mut world);
    let errors = std::collections::BTreeMap::new();
    let member = world.persons[anchor].member.expect("the anchor's account").to_string();
    let mut day = Day::new(&world, &errors, home, 1);
    let a =
        day.call("offer_sale", &json!({ "counterparty": member, "you_are": "buyer", "amount": "30.00", "days": 30 }));
    assert!(!a.is_error, "{}", a.text);
    let acts = day.acts.clone();
    let seen = world.seen_of(home);
    let r = world.run_day(1, home, &acts, seen);
    let digest = match r.as_slice() {
        [ActResult::Opened { digest }] => digest.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!((cash(&world, home), cash(&world, supplier)), (100_000, 100_000), "nothing paid in cash");
    assert!(matches!(world.traded.as_slice(), [t] if t.recorded && t.seller == anchor && t.or == Some(supplier)));

    // Nothing is said beside it of declining: no cash of the anchor's moves.
    // The request is said to the anchor as its own sale.
    let note = day_note(&world, anchor);
    assert!(note.contains(" sent you: ") && !note.contains("declined, "), "{note}");
    let id = world.persons[home].member.expect("the home's account");
    assert!(note.contains(&format!("sent you: you sell to member {id} for 30.00")), "{note}");

    // Its every offer declined: bought from the supplier in cash when the day is over.
    let seen = world.seen_of(anchor);
    let r = world.run_day(1, anchor, &[Act::Decline { digest }], seen);
    assert!(matches!(r.as_slice(), [ActResult::Declined { .. }]), "{r:?}");
    world.close_tick();
    assert_eq!((cash(&world, home), cash(&world, supplier), cash(&world, anchor)), (97_000, 103_000, 100_000));
    assert!(matches!(world.traded.as_slice(), [t] if t.declined && t.seller == supplier), "{:?}", world.traded);
}

/// **A service moves no draw**: with every purchase a service, a home buys on
/// the same days and sells on the same days as with none, and every purchase
/// of a home that is neither the anchor nor the supplier is the anchor's on
/// edet or the supplier's in cash.
///
/// Mutations that bite: draw the service coin before the anchor's two; make a
/// service of a day with no purchase drawn (`buy.is_some()` dropped).
#[test]
fn a_service_moves_no_draw() {
    let (mut off, cfg) = supplied(0);
    let (mut on, _) = supplied(1_000_000);
    let supplier = edet_civitas::world::supplier_index(&cfg);
    let everybody: Vec<usize> = (0..off.persons.len()).collect();
    let mut services = 0;
    for t in 1..=40 {
        off.open_tick(t, everybody.clone());
        on.open_tick(t, everybody.clone());
        for i in 0..off.persons.len() {
            let (a, b) = (&off.persons[i].money, &on.persons[i].money);
            assert_eq!(a.buy_from.is_some(), b.buy_from.is_some(), "day {t}, person {i}: a purchase moved");
            assert_eq!(a.sell_to, b.sell_to, "day {t}, person {i}: a sale moved");
            if i != 0 && i != supplier && on.persons[i].joined_tick <= t {
                if let Some((seller, _)) = b.buy_from {
                    assert_eq!((seller, b.buy_or), (0, Some(supplier)), "day {t}, person {i}");
                    services += 1;
                }
            }
            assert!(a.buy_or.is_none(), "no service where none is drawn");
        }
    }
    assert!(services > 20, "{services} services in forty days");
}

/// **A service is drawn by its kind and named by it, and the kinds move no
/// draw** (`SocialConfig::service_kinds`): with two kinds far apart, every
/// service is one of them, its amount is in its own band, the small kind is
/// drawn more often as its share says, and the note names it; who sells,
/// who buys and which day's purchase is a service are what they are without
/// the kinds. Shares that do not add up to a million, or kinds where no
/// service is drawn, are refused.
///
/// Mutations that bite: draw the kind's coin before the service coin; keep
/// the town's band for a kind; name "a service" whatever the kind.
#[test]
fn a_service_is_drawn_by_its_kind_and_named_by_it() {
    use edet_civitas::config::ServiceKind;

    let kind = |name: &str, share_ppm, min_minor, max_minor| ServiceKind {
        name: name.into(),
        share_ppm,
        min_minor,
        max_minor,
        goods: false,
        trades: Vec::new(),
    };
    let kinds = vec![kind("groceries", 800_000, 1_000, 2_000), kind("a school term", 200_000, 400_000, 600_000)];
    let (mut plain, cfg) = supplied(500_000);
    let (mut kinded, _) = supplied_with(500_000, kinds.clone());
    let supplier = edet_civitas::world::supplier_index(&cfg);
    let everybody: Vec<usize> = (0..plain.persons.len()).collect();
    let (mut small, mut large) = (Vec::new(), Vec::new());
    let mut named = false;
    for t in 1..=40 {
        plain.open_tick(t, everybody.clone());
        kinded.open_tick(t, everybody.clone());
        for i in 0..plain.persons.len() {
            let (a, b) = (&plain.persons[i].money, &kinded.persons[i].money);
            assert_eq!(a.buy_from.map(|(s, _)| s), b.buy_from.map(|(s, _)| s), "day {t}, person {i}: a seller moved");
            assert_eq!((a.sell_to, a.buy_or), (b.sell_to, b.buy_or), "day {t}, person {i}: a draw moved");
            match (b.buy_or, b.buy_kind, b.buy_from) {
                (Some(_), Some(0), Some((_, amount))) => small.push(amount),
                (Some(_), Some(1), Some((_, amount))) => large.push(amount),
                (Some(_), k, _) => panic!("day {t}, person {i}: a service of kind {k:?}"),
                (None, k, _) => assert!(k.is_none(), "day {t}, person {i}: a kind with no service"),
            }
            if b.buy_or.is_some() && i != supplier && !named {
                let note = day_note(&kinded, i);
                named = note.contains("of groceries today") || note.contains("of a school term today");
                assert!(!note.contains("of a service today"), "{note}");
            }
        }
    }
    assert!(named, "a note named the kind");
    assert!(small.len() > 2 * large.len() && !large.is_empty(), "{} small, {} large", small.len(), large.len());
    assert!(small.iter().max() < large.iter().min(), "small {small:?}, large {large:?}");

    let mut c = cfg.clone();
    c.social.service_kinds = kinds.clone();
    c.social.service_kinds[0].share_ppm = 700_000;
    assert!(c.check().unwrap_err().contains("add up to 900000"));
    c.social.service_kinds = kinds;
    c.social.services_ppm = 0;
    assert!(c.check().unwrap_err().contains("no service is drawn"));
}

/// **A household's own bill cap stands in for the town's**
/// (`Household::bills_max_of_income_ppm`): with none, an administration
/// whose costs are above what it is paid from outside keeps them; absent,
/// the town's cap holds its bills under its income; and the cap moves no
/// draw, so the two open on the same day with the same income.
///
/// Mutation that bites: read the town's cap whatever the household says.
#[test]
fn a_household_s_own_bill_cap_stands_in_for_the_town_s() {
    use edet_civitas::config::Household;
    use edet_civitas::world::economy::{Economy, MONTH};

    let mut cfg = config().economy;
    cfg.bills_max_of_income_ppm = 950_000;
    let h = Household { bills_pct: 3_000, ..Default::default() };
    let open = |h: &Household| {
        let mut e = Economy::new(&cfg, 5);
        e.open_purse(0, h);
        e.purses.remove(0)
    };
    let (town, own) = (open(&h), open(&Household { bills_max_of_income_ppm: Some(0), ..h }));
    let monthly = |p: &edet_civitas::world::economy::Purse| p.income_base * MONTH / p.income_period;
    assert!(town.bill_base <= monthly(&town), "the town's cap holds: {} against {}", town.bill_base, monthly(&town));
    assert!(own.bill_base > monthly(&own) * 2, "no cap of its own: {} against {}", own.bill_base, monthly(&own));
    assert_eq!((town.income_base, town.income_period), (own.income_base, own.income_period), "no draw moved");
}

/// **The anchor trades by its dials alone** (`SocialConfig::anchor_by_dials`):
/// it draws no customer or supplier of its own, and a home's own draw never
/// names it; what names it is a service. The draws are dropped after they
/// are made, so every trade that does not name the anchor is the one it was.
///
/// Mutations that bite: keep the anchor's own draws (`None if dials_only ==
/// Some(i)`); keep a home's draw that names it (`not_it` as the identity).
#[test]
fn the_anchor_trades_by_its_dials_alone() {
    let adjust = |on: bool| {
        move |c: &mut RunConfig| {
            c.social.buys_from_anchor_ppm = Some(0);
            c.social.sells_to_anchor_ppm = Some(0);
            c.social.anchor_by_dials = on;
        }
    };
    let (mut off, _) = supplied_by(300_000, Vec::new(), adjust(false));
    let (mut on, _) = supplied_by(300_000, Vec::new(), adjust(true));
    let anchor = off.persons.iter().position(|p| p.anchor).expect("an anchor");
    let everybody: Vec<usize> = (0..off.persons.len()).collect();
    let stray = |m: &edet_civitas::world::economy::CashNews| {
        m.buy_from.is_some_and(|(s, _)| s == anchor && m.buy_or.is_none())
            || m.sell_to.is_some_and(|(b, _)| b == anchor)
    };
    let (mut own, mut strays) = (0, 0);
    for t in 1..=40 {
        off.open_tick(t, everybody.clone());
        on.open_tick(t, everybody.clone());
        for i in 0..off.persons.len() {
            let (a, b) = (&off.persons[i].money, &on.persons[i].money);
            if i == anchor {
                own += usize::from(a.buy_from.is_some() || a.sell_to.is_some());
                assert!(b.buy_from.is_none() && b.sell_to.is_none(), "day {t}: the anchor drew a trade of its own");
                continue;
            }
            strays += usize::from(stray(a));
            assert!(!stray(b), "day {t}, person {i}: a draw names the anchor: {:?} {:?}", b.buy_from, b.sell_to);
            // A note holds the latest trade drawn, so a draw dropped leaves
            // an earlier one: compared where the first town's names another,
            // or is a service, which is never dropped.
            if a.buy_from.is_some_and(|(s, _)| s != anchor) || a.buy_or.is_some() {
                assert_eq!((a.buy_from, a.buy_or), (b.buy_from, b.buy_or), "day {t}, person {i}: a purchase moved");
            }
            if a.sell_to.is_some_and(|(j, _)| j != anchor) {
                assert_eq!(a.sell_to, b.sell_to, "day {t}, person {i}: a sale moved");
            }
        }
    }
    assert!(own > 0 && strays > 0, "without it the anchor drew its own ({own}) and was drawn ({strays})");
}

/// **A home's sale to the anchor is the anchor's purchase to record**
/// (`SocialConfig::anchor_records_purchases`), a member's as a newcomer's:
/// it is on the anchor's note with how it would be paid as it stands, the
/// seller's note says the anchor records it, and it is settled on the
/// anchor's day, never the seller's. **Left off edet, it is not bought, with
/// the cash to pay it, and nothing is owed**, even where a declined trade is
/// (`EconomyConfig::owe_unpaid_trades`): leaving a supply off edet is the
/// anchor's way to refuse it and its cash is for its bills, and both lines
/// say so, as they say that declined it is not bought.
///
/// Mutations that bite: carry only a newcomer's sale (drop `anchor_s`); drop
/// the split from the anchor's line; pay the anchor's purchase left off edet
/// in cash (`left_off_edet`); say what a purchase left off edet costs in cash
/// on either line, or `DECLINED_PAID`.
#[test]
fn a_home_s_sale_to_the_anchor_is_its_purchase_to_record_and_unbought_off_edet() {
    use edet_civitas::prompt::{
        CARRIED_TO_ANCHOR, DECLINED_UNBOUGHT_BUY, DECLINED_UNBOUGHT_SELL, LEFT_OFF_UNBOUGHT_BUY, LEFT_OFF_UNBOUGHT_SELL,
    };

    let (mut world, _) = supplied_by(0, Vec::new(), |c| {
        c.social.sells_to_anchor_ppm = Some(1_000_000);
        c.social.anchor_by_dials = true;
        c.social.anchor_records_purchases = true;
        c.economy.owe_unpaid_trades = true;
    });
    let anchor = world.persons.iter().position(|p| p.anchor).expect("an anchor");
    let everybody: Vec<usize> = (0..world.persons.len()).collect();
    let mut found = None;
    for t in 1..=60 {
        world.open_tick(t, everybody.clone());
        let home = (0..world.persons.len()).find(|&i| {
            let m = &world.persons[i].money;
            i != anchor
                && world.persons[i].member.is_some()
                && m.sell_to.is_some_and(|(b, amount)| b == anchor && amount > 2_000)
        });
        if let Some(home) = home {
            found = Some((t, home));
            break;
        }
    }
    let Some((t, home)) = found else { panic!("no member sold to the anchor") };
    let (_, amount) = world.persons[home].money.sell_to.expect("the sale");
    assert!(world.persons[home].money.sell_carried, "the sale is the anchor's to record");
    assert!(world.persons[anchor]
        .money
        .town_sales
        .iter()
        .any(|&(s, a, _)| s == home && a == amount));
    let theirs = day_note(&world, home);
    assert!(
        theirs.contains(&format!("{CARRIED_TO_ANCHOR}{LEFT_OFF_UNBOUGHT_SELL}{DECLINED_UNBOUGHT_SELL}")),
        "{theirs}"
    );
    let its = day_note(&world, anchor);
    let line = its
        .lines()
        .find(|l| l.contains(&format!("of what {}", world.name_of(home))))
        .unwrap_or_else(|| panic!("{its}"));
    assert!(line.contains("As it stands, at 30 days: "), "{line}");
    assert!(line.contains(&format!("{LEFT_OFF_UNBOUGHT_BUY}{DECLINED_UNBOUGHT_BUY}")), "{line}");

    // The seller's day settles nothing of it; the anchor's, with the cash,
    // does not buy it and owes nothing.
    world.economy.purses[anchor].cash = 10_000_000;
    let seen = world.seen_of(home);
    world.run_day(t, home, &[], seen);
    assert!(world.settled.iter().all(|s| s.seller != home || s.buyer != anchor), "{:?}", world.settled);
    let before = world.economy.purses[home].cash;
    let seen = world.seen_of(anchor);
    world.run_day(t, anchor, &[], seen);
    let s = world
        .settled
        .iter()
        .find(|s| s.buyer == anchor && s.seller == home)
        .expect("settled");
    assert!(!s.paid && s.owed == 0, "{s:?}");
    assert!(world.economy.purses[anchor].owed.is_empty(), "{:?}", world.economy.purses[anchor].owed);
    assert_eq!((world.economy.purses[anchor].cash, world.economy.purses[home].cash), (10_000_000, before));
}

/// **A home's own purchase says what it would owe on edet, where the town
/// says so** (`EconomyConfig::show_purchase_cost`): its bill, a service and a
/// purchase from another home each carry how they would be paid as they
/// stand, and nothing else of the note moves. Off, no home's line says it.
///
/// Mutations that bite: leave the switch unread (`cost` always empty, or
/// always the split); drop the split from one of the three lines; give it to
/// a person with no account.
#[test]
fn a_home_s_own_purchase_says_what_it_would_owe_where_the_town_says_so() {
    const STANDS: &str = " As it stands, at 30 days: ";
    let town = |on: bool| {
        supplied_by(300_000, Vec::new(), move |c| {
            c.economy.bills_to_anchor_ppm = 400_000;
            c.economy.show_purchase_cost = on;
        })
        .0
    };
    let (mut off, mut on) = (town(false), town(true));
    let anchor = on.persons.iter().position(|p| p.anchor).expect("an anchor");
    let everybody: Vec<usize> = (0..on.persons.len()).collect();
    let (mut bill, mut service, mut purchase) = (0, 0, 0);
    for t in 1..=40 {
        off.open_tick(t, everybody.clone());
        on.open_tick(t, everybody.clone());
        for i in (0..on.persons.len()).filter(|&i| i != anchor) {
            let (a, b) = (day_note(&off, i), day_note(&on, i));
            assert!(!a.contains(STANDS), "day {t}, person {i}, off: {a}");
            let (la, lb): (Vec<_>, Vec<_>) = (a.lines().collect(), b.lines().collect());
            assert_eq!(la.len(), lb.len(), "day {t}, person {i}: {a}\n---\n{b}");
            for (x, y) in la.iter().zip(&lb) {
                if x == y {
                    continue;
                }
                assert!(on.persons[i].member.is_some(), "day {t}, person {i} has no account: {y}");
                assert!(y.contains(STANDS) && y.len() > x.len(), "day {t}, person {i}: {x}\n{y}");
                if y.starts_with("Your bill:") {
                    bill += 1;
                } else if y.contains("supplies on edet") {
                    service += 1;
                } else if y.starts_with("Your trade: you need") {
                    purchase += 1;
                } else {
                    panic!("day {t}, person {i}: a line no purchase is: {y}");
                }
            }
        }
    }
    assert!(bill > 0 && service > 0 && purchase > 0, "bill {bill}, service {service}, purchase {purchase}");
}

/// **A purchase the anchor records is not bought once declined**
/// (`World::anchor_records`): with the cash to pay it, and where a declined
/// trade is owed (`EconomyConfig::owe_unpaid_trades`), nothing moves and
/// nothing is owed. The seller is told so beside the offer, and a newcomer
/// selling to the anchor on its own note, as a member is.
///
/// Mutations that bite: settle the anchor's declined purchase in cash
/// (`anchor_records` false in `settle_declined`); drop the anchor's case from
/// the line beside the offer (`if_declined`); say `DECLINED_PAID` to a
/// newcomer selling to the anchor.
#[test]
fn the_anchor_s_purchase_declined_is_not_bought() {
    use edet_civitas::acts::{Act, ActResult};
    use edet_civitas::prompt::{CARRIED_SELL, DECLINED_UNBOUGHT_SELL, LEFT_OFF_UNBOUGHT_SELL};
    use edet_civitas::tools::Day;
    use serde_json::json;

    let town = || {
        supplied_by(0, Vec::new(), |c| {
            c.social.sells_to_anchor_ppm = Some(1_000_000);
            c.social.anchor_by_dials = true;
            c.social.anchor_records_purchases = true;
            c.economy.owe_unpaid_trades = true;
        })
        .0
    };
    // The first day somebody sells to the anchor, a member or not.
    let first = |world: &mut edet_civitas::world::World, member: bool| {
        let anchor = world.persons.iter().position(|p| p.anchor).expect("an anchor");
        let everybody: Vec<usize> = (0..world.persons.len()).collect();
        (1..=60u64)
            .find_map(|t| {
                world.open_tick(t, everybody.clone());
                (0..world.persons.len())
                    .find(|&i| {
                        i != anchor
                            && world.persons[i].member.is_some() == member
                            && world.persons[i].money.sell_to.is_some_and(|(b, a)| b == anchor && a > 2_000)
                    })
                    .map(|i| (anchor, t, i))
            })
            .expect("in sixty days somebody sells to the anchor")
    };

    let mut world = town();
    let (_, _, newcomer) = first(&mut world, false);
    let note = day_note(&world, newcomer);
    assert!(note.contains(&format!("{CARRIED_SELL}{LEFT_OFF_UNBOUGHT_SELL}{DECLINED_UNBOUGHT_SELL}")), "{note}");

    let mut world = town();
    let (anchor, t, home) = first(&mut world, true);
    let (_, amount) = world.persons[home].money.sell_to.expect("the sale");
    // This one trade alone, and the cash to pay it.
    world.persons[anchor].money.town_sales.retain(|&(s, _, _)| s == home);
    world.persons[anchor].money.buy_from = None;
    world.persons[anchor].money.sell_to = None;
    world.persons[home].money.buy_from = None;
    world.economy.purses[anchor].cash = 10_000_000;
    let errors = std::collections::BTreeMap::new();
    let mut day = Day::new(&world, &errors, anchor, t);
    let to = world.persons[home].member.expect("a member").to_string();
    let amount_text = edet_civitas::fmt_minor(amount);
    let a =
        day.call("offer_sale", &json!({ "counterparty": to, "you_are": "buyer", "amount": amount_text, "days": 30 }));
    assert!(!a.is_error, "{}", a.text);
    let seen = world.seen_of(anchor);
    let r = world.run_day(t, anchor, &day.acts.clone(), seen);
    let digest = r
        .iter()
        .find_map(|x| match x {
            ActResult::Opened { digest } => Some(digest.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{r:?}"));
    let theirs = day_note(&world, home);
    assert!(theirs.contains("declined, they do not buy it, and no cash moves"), "{theirs}");
    let seen = world.seen_of(home);
    world.run_day(t, home, &[Act::Decline { digest }], seen);
    let before = (world.economy.purses[anchor].cash, world.economy.purses[home].cash);
    world.close_tick();
    assert_eq!((world.economy.purses[anchor].cash, world.economy.purses[home].cash), before);
    let s = world
        .settled
        .iter()
        .find(|s| s.declined && s.buyer == anchor && s.seller == home)
        .expect("settled at the close");
    assert!(!s.paid && s.owed == 0, "{s:?}");
    assert!(world.economy.purses[anchor].owed.is_empty(), "{:?}", world.economy.purses[anchor].owed);
}

/// **A trade whose every offer is declined owes what cash cannot pay**
/// (`EconomyConfig::owe_unpaid_trades`): the buyer pays what it has at the
/// close and owes the rest, the signer told so beside the offer, and its
/// income pays it, after its bills, into the seller's cash.
///
/// Mutations that bite: leave `owe` false in `settle_declined`; say the old
/// "if you have the cash" beside the offer; pay nothing of `Purse::owed`
/// out of income.
#[test]
fn a_declined_trade_owes_what_cash_cannot_pay() {
    use edet_civitas::acts::{Act, ActResult};
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use serde_json::json;

    let mut cfg = config();
    cfg.economy.owe_unpaid_trades = true;
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let (me, other) = (1, 2);
    let errors = std::collections::BTreeMap::new();
    world.open_tick(1, vec![me]);
    world.persons[me].money.buy_from = None;
    world.persons[me].money.sell_to = Some((other, 5_000));
    world.persons[me].money.town_sales.clear();
    world.economy.purses[me].cash = 100_000;
    world.economy.purses[other].cash = 1_000;
    let note = day_note(&world, me);
    assert!(note.contains(edet_civitas::prompt::DECLINED_OWES_SELL), "{note}");
    let mut day = Day::new(&world, &errors, me, 1);
    let to = world.persons[other].member.expect("a member").to_string();
    let a = day.call("offer_sale", &json!({ "counterparty": to, "you_are": "seller", "amount": "50.00", "days": 30 }));
    assert!(!a.is_error, "{}", a.text);
    let seen = world.seen_of(me);
    let r = world.run_day(1, me, &day.acts.clone(), seen);
    let ActResult::Opened { digest } = &r[0] else { panic!("{r:?}") };
    let theirs = day_note(&world, other);
    assert!(theirs.contains("and what your cash cannot pay you owe them"), "{theirs}");
    let seen = world.seen_of(other);
    world.run_day(1, other, &[Act::Decline { digest: digest.clone() }], seen);
    world.close_tick();
    assert_eq!((world.economy.purses[me].cash, world.economy.purses[other].cash), (101_000, 0));
    assert_eq!(world.economy.purses[other].owed.get(&me), Some(&4_000));
    let s = world.settled.iter().find(|s| s.declined).expect("settled at the close");
    assert!(!s.paid && s.owed == 4_000, "{s:?}");

    // Its income pays it, after its bills, into the seller's cash.
    for d in 2..=32 {
        world.open_tick(d, Vec::new());
        if world.persons[other].money.owed_paid > 0 {
            break;
        }
    }
    let paid = world.persons[other].money.owed_paid;
    assert!(paid > 0, "a month of income paid nothing of what it owed");
    assert_eq!(world.persons[me].money.owed_received, paid);
    assert_eq!(world.economy.purses[other].owed.get(&me).copied().unwrap_or(0), 4_000 - paid);
}

/// **A name's ceiling bounds what they owe, not one request**
/// (`Instruction::AcceptFrom`), as the wallet's trusted list does
/// (`ui/wallet/src/lib/policy.ts::TrustedMember`): three purchases under the
/// ceiling one by one are signed only while what the name owes the owner,
/// what this pass signed them and the purchase stay within it, the next pass
/// counting what the ledger now shows them owing; and a sale of theirs to the
/// owner is no request of theirs to judge.
///
/// Mutations that bite: leave out what this pass signed (`drawn`); leave
/// out what the ledger shows them owing; sign an offer whatever its
/// direction.
#[test]
fn a_name_s_ceiling_bounds_what_they_owe_not_one_request() {
    use edet_civitas::acts::ActResult;
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, vec![0, 4]);
    let (owner, name) = (0u64, 4u64);
    let (o_person, n_person) =
        (world.person_of_member(owner).expect("a person"), world.person_of_member(name).expect("a person"));
    let errors = std::collections::BTreeMap::new();
    let mut day = Day::new(&world, &errors, o_person, 1);
    let set = day.call("set_instruction", &json!({ "kind": "accept_from", "member": name, "max_amount": "100" }));
    assert!(!set.is_error, "{}", set.text);
    let seen = world.seen_of(o_person);
    world.run_day(1, o_person, &day.acts, seen);

    // Three purchases of 40, 41 and 42, and a sale of 10 to the owner, the
    // day's purchase from them and its sale to them.
    draw(&mut world, n_person, o_person, false, 12_300);
    world.persons[n_person].money.sell_to = Some((o_person, 1_000));
    let mut day = Day::new(&world, &errors, n_person, 1);
    for amount in ["40.00", "41.00", "42.00"] {
        let a = day.call(
            "offer_sale",
            &json!({ "counterparty": owner.to_string(), "you_are": "buyer", "amount": amount, "days": 30 }),
        );
        assert!(!a.is_error, "{}", a.text);
    }
    let a = day.call(
        "offer_sale",
        &json!({ "counterparty": owner.to_string(), "you_are": "seller", "amount": "10.00", "days": 30 }),
    );
    assert!(!a.is_error, "{}", a.text);
    let seen = world.seen_of(n_person);
    let opened = world.run_day(1, n_person, &day.acts, seen);
    assert_eq!(opened.iter().filter(|r| matches!(r, ActResult::Opened { .. })).count(), 4, "{opened:?}");

    // Any two fit under 100; the third does not, and the sale is not theirs.
    let (fired, results) = world.fire_instructions(1);
    assert_eq!(fired.len(), 2, "{fired:?}");
    assert!(results.iter().all(|r| matches!(r, ActResult::Applied { .. })), "{results:?}");
    let owed: u64 = world
        .st()
        .contracts
        .values()
        .filter(|c| c.creditor == owner && c.debtor == name)
        .map(|c| c.uncovered)
        .sum();
    assert!(owed + 4_000 > 10_000, "the two booked leave room for no third: {owed}");

    // The next pass reads what the ledger shows them owing.
    let (fired, _) = world.fire_instructions(1);
    assert!(fired.is_empty(), "{fired:?}");
}

/// **What a supporter's sale pays down for the members it lists is said**
/// (`Sale::supported`): the parties' line names it, the member it paid down
/// is told, and the index has it. A founder lists the newcomer it seated,
/// who owes for its first purchase, at half its sales; another founder buys
/// from it out of its balance.
///
/// Mutations that bite: record nothing supported (`sale_after`); leave the
/// support out of the paid line; tell the beneficiary nothing.
#[test]
fn a_supporter_s_sale_says_what_it_paid_down_for_whom() {
    use edet_civitas::tools::Day;
    use edet_civitas::world::{genesis, World};
    use serde_json::json;

    let cfg = config();
    let cards = edet_civitas::config::load_cards(&cfg).expect("the deck loads");
    let mut world = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    world.open_tick(1, Vec::new());
    let founder = world.persons.iter().position(|p| p.founder && !p.anchor).expect("a founder");
    let other = world
        .persons
        .iter()
        .position(|p| p.founder && !p.anchor && p.index != founder)
        .expect("a second founder");
    let outsider = world.persons.iter().position(|p| p.member.is_none()).expect("an outsider");
    let address = world.persons[outsider].address();
    trade(
        &mut world,
        1,
        founder,
        outsider,
        json!({ "counterparty": address, "you_are": "buyer", "amount": "40.00", "days": 30 }),
    );
    let n = world.persons[outsider].member.expect("seated");
    // Its first purchase, from the other founder: it owes for it, and the
    // other founder holds the cover it was paid.
    trade(
        &mut world,
        1,
        other,
        outsider,
        json!({ "counterparty": n.to_string(), "you_are": "seller", "amount": "100.00", "days": 30 }),
    );
    let owes = world.st().members[&n].debt_out;
    assert!(owes > 0);

    let errors = std::collections::BTreeMap::new();
    let mut day = Day::new(&world, &errors, founder, 1);
    let listed = day.call("support", &json!({ "beneficiaries": [{ "member": n, "weight": 0.5 }] }));
    assert!(!listed.is_error, "{}", listed.text);
    let seen = world.seen_of(founder);
    world.run_day(1, founder, &day.acts, seen);

    // The other founder buys 20 from the founder out of its balance.
    let fid = world.persons[founder].member.expect("a member");
    for p in [other, outsider] {
        world.persons[p].news.clear();
    }
    trade(
        &mut world,
        1,
        other,
        founder,
        json!({ "counterparty": fid.to_string(), "you_are": "buyer", "amount": "20.00", "days": 30 }),
    );
    let sale = world
        .sales
        .iter()
        .find(|s| s.seller == founder && s.buyer == other)
        .expect("the sale is recorded")
        .clone();
    let paid = owes - world.st().members[&n].debt_out;
    assert!(paid > 0 && sale.supported == vec![(outsider, paid)], "{sale:?}, {paid}");
    let line = world.persons[other].news.join("\n");
    let name = world.name_of(outsider);
    assert!(
        line.contains(&format!(
            "support lists them, it paid down what {name} owes by {}",
            edet_civitas::fmt_minor(paid)
        )),
        "{line}"
    );
    let told = world.persons[outsider].news.join("\n");
    assert!(told.contains(&format!("support paid down {} of what you owe", edet_civitas::fmt_minor(paid))), "{told}");
}

// ------------------------------------------------------------ goods and hours --

/// **A town where goods and hours stand behind a sale** (`EconomyConfig::stock`):
/// the supplied town (`supplied_by`), the goods share of a sale a third, priced
/// where `priced` says, the cooperative recording its purchases, and each
/// card's household trading with goods where `goods` admits its name and
/// employed where `employed` does.
fn stocked(
    priced: bool,
    services_ppm: u64,
    kinds: Vec<edet_civitas::config::ServiceKind>,
    goods: &dyn Fn(&str) -> bool,
    employed: &dyn Fn(&str) -> bool,
) -> (edet_civitas::world::World, RunConfig) {
    stocked_at(priced, services_ppm, kinds, goods, employed, None)
}

/// `stocked`, with the cooperative's margin (`Stock::anchor_margin_ppm`).
fn stocked_at(
    priced: bool,
    services_ppm: u64,
    kinds: Vec<edet_civitas::config::ServiceKind>,
    goods: &dyn Fn(&str) -> bool,
    employed: &dyn Fn(&str) -> bool,
    anchor_margin_ppm: Option<u64>,
) -> (edet_civitas::world::World, RunConfig) {
    use edet_civitas::config::{load_cards, Stock};
    let (world, cfg) = supplied_by(services_ppm, kinds, |cfg| {
        cfg.economy.stock = Some(Stock { goods_ppm: GOODS_PPM, priced, restock_below_ppm: None, anchor_margin_ppm });
        cfg.social.anchor_records_purchases = true;
        for card in load_cards(cfg).expect("the deck loads") {
            let h = cfg.households.entry(card.name.clone()).or_default();
            (h.goods, h.employed) = (goods(&card.name), employed(&card.name));
        }
    });
    cfg.check().expect("a town with goods and hours is a town");
    (world, cfg)
}

/// The goods share of a sale in the towns of these tests.
const GOODS_PPM: u64 = 333_333;

/// The households of a stocked town that are neither the cooperative nor the
/// administration and are in the town on `tick`; members first where
/// `members` says so, and only members.
fn homes(world: &edet_civitas::world::World, tick: u64, members: bool) -> Vec<usize> {
    world
        .persons
        .iter()
        .filter(|p| !p.anchor && !p.supplier && p.joined_tick <= tick && (!members || p.member.is_some()))
        .map(|p| p.index)
        .collect()
}

/// Goods enough for any sale of these tests.
fn plenty() -> edet_civitas::world::stock::Goods {
    edet_civitas::world::stock::Goods { held: 1 << 40, cost: 0, opening: 1 << 40 }
}

/// Shelves enough for any order of these tests: the cooperative's, which
/// sells at what it paid (`Economy::held_cost`).
fn shelves() -> edet_civitas::world::stock::Goods {
    edet_civitas::world::stock::Goods { held: 1 << 30, cost: 1 << 30, opening: 0 }
}

/// The goods a sale of `quantity` takes of its seller's (`Stock::goods_ppm`).
fn goods_of(quantity: u64) -> u64 {
    (quantity as u128 * GOODS_PPM as u128).div_ceil(edet_civitas::world::economy::PPM as u128) as u64
}

/// Every key named anywhere in a JSON value.
fn keys_in(v: &serde_json::Value, out: &mut std::collections::BTreeSet<String>) {
    match v {
        serde_json::Value::Object(m) => {
            for (k, x) in m {
                out.insert(k.clone());
                keys_in(x, out);
            }
        }
        serde_json::Value::Array(a) => a.iter().for_each(|x| keys_in(x, out)),
        _ => {}
    }
}

/// A scripted run of `cfg` lived to its end in a fresh directory, and every
/// key its index's days name.
fn lived_and_indexed(cfg: RunConfig, name: &str) -> (std::path::PathBuf, std::collections::BTreeSet<String>) {
    let dir = std::env::temp_dir().join(format!("edet-civitas-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut model = Scripted;
    let mut runner = Runner::start(cfg, &dir, model.name()).expect("a scripted run starts");
    let opts = Options { api_key_file: None, days: None };
    runner.live(&mut model, &opts, &mut |_| {}).expect("the run lives to its end");
    edet_civitas::index::build(&dir).expect("the index builds");
    let days = std::fs::read_to_string(dir.join("player").join("days.jsonl")).expect("the index's days");
    let mut keys = std::collections::BTreeSet::new();
    for line in days.lines() {
        keys_in(&serde_json::from_str(line).expect("a day"), &mut keys);
    }
    (dir, keys)
}

/// **With no goods and hours, the town is the one every earlier tape was
/// lived in** (`EconomyConfig::stock`): a manifest that names no dial reads as
/// none, a household as selling its hours alone on every day, a kind of
/// service as no goods, and written back none of them is named, so an earlier
/// manifest is the same manifest; goods or an employer are refused without
/// the dial, and where a manifest names them anyway they move no draw and
/// open no goods; every sale is supplied whole and a delivery moves nothing;
/// and neither the readout nor the index says a word of goods, hours or
/// orders.
///
/// Mutations that bite: write `stock` when it is none; give a home its
/// employer whatever the dial; write the index's goods and hours whatever the
/// dial.
#[test]
fn with_no_stock_the_town_is_the_one_every_earlier_tape_was_lived_in() {
    use edet_civitas::config::{EconomyConfig, Household, ServiceKind};
    use edet_civitas::shortfall::{read, Days};
    use edet_civitas::world::{genesis, World};
    use serde_json::json;

    let cfg = config();
    assert!(cfg.economy.stock.is_none(), "a fresh configuration has no goods and hours");
    let written = serde_json::to_value(&cfg).expect("json");
    let mut keys = std::collections::BTreeSet::new();
    keys_in(&written, &mut keys);
    for key in ["stock", "goods", "employed", "goods_ppm", "priced"] {
        assert!(!keys.contains(key), "{key} is written for a town without the dial");
    }
    let mut v = serde_json::to_value(&cfg.economy).expect("json");
    v.as_object_mut().expect("an object").remove("stock");
    let old: EconomyConfig = serde_json::from_value(v).expect("an economy without the dial reads");
    assert!(old.stock.is_none(), "absent is none");
    let h: Household = serde_json::from_value(json!({})).expect("a household of nothing reads");
    assert!(!h.goods && !h.employed, "absent is hours alone, every day");
    let k: ServiceKind =
        serde_json::from_value(json!({ "name": "repairs", "share_ppm": 1_000_000, "min_minor": 1, "max_minor": 2 }))
            .expect("a kind without the word reads");
    assert!(!k.goods, "absent is no goods");

    // Goods and an employer need the dial; named anyway, they are nothing.
    let mut named = config();
    let cards = edet_civitas::config::load_cards(&named).expect("the deck loads");
    for card in &cards {
        let h = named.households.entry(card.name.clone()).or_default();
        (h.goods, h.employed) = (true, true);
    }
    let refused = named.check().expect_err("goods without the dial are refused");
    assert!(refused.contains("economy.stock is absent"), "{refused}");
    let mut plain = World::found(&cfg, &genesis(&cfg, &cards)).expect("the town is founded");
    let mut with = World::found(&named, &genesis(&named, &cards)).expect("the town is founded");
    let everybody: Vec<usize> = (0..plain.persons.len()).collect();
    for t in 1..=30 {
        plain.open_tick(t, everybody.clone());
        with.open_tick(t, everybody.clone());
        for i in 0..plain.persons.len() {
            let (a, b) = (&plain.persons[i].money, &with.persons[i].money);
            assert_eq!((a.buy_from, a.sell_to), (b.buy_from, b.sell_to), "day {t}, person {i}: a draw moved");
            let p = &with.economy.purses[i];
            assert!(p.goods.is_none() && !p.employed, "day {t}, person {i} holds goods or an employer");
            assert!(with.economy.supply(i, u64::MAX / 4, None).short.is_none(), "a sale short without the dial");
        }
    }
    let before = with.economy.purses.clone();
    with.economy.deliver(1, 2, 10_000, None);
    assert!(
        with.economy
            .purses
            .iter()
            .zip(&before)
            .all(|(a, b)| (a.goods, a.sold_today, a.work_today) == (b.goods, b.sold_today, b.work_today)),
        "a delivery moved something without the dial"
    );

    let r = read(&cfg, 40, Days::Seated).expect("the readout");
    assert!(r.stock.is_none());
    let text = r.text();
    for word in ["goods", "hours homes", "stop bar"] {
        assert!(!text.contains(word), "{word}: {text}");
    }

    let mut small = config();
    (small.turn_budget, small.target_ticks) = (80, 10);
    let (dir, keys) = lived_and_indexed(small, "no-stock");
    for key in ["goods", "sold_today", "full_day", "work_today", "price_ppm", "own_hours", "lost", "orders"] {
        assert!(!keys.contains(key), "the index writes {key} without the dial");
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// **Goods and hours move no draw** (`EconomyConfig::stock`): over three
/// hundred days of sixty households, some trading with goods and some
/// employed, every trade a household's day brings under the dial is the one
/// it brings without it, with the same counterparty, at the seller's price
/// (`Stock::priced`) where the town's was; an employed home's trade with
/// another home is dropped on its employer's days and on no other day, a
/// service it buys never; and its income, bills and cuts are the same.
///
/// Mutations that bite: drop an employed home's trades before they are drawn
/// (its coins skipped); draw one more coin of the anchor's stream under the
/// dial; price a sale at the buyer's price; keep an employed home's trades on
/// its employer's days.
#[test]
fn stock_moves_no_draw() {
    use edet_civitas::config::{deck, load_cards, Household, Stock};
    use edet_civitas::world::economy::{Economy, PPM};
    use edet_civitas::world::social::Social;
    use edet_civitas::world::stock::own_day_of_week;

    let mut cfg = config();
    cfg.social.services_ppm = 300_000;
    let names: Vec<String> = deck(&load_cards(&cfg).expect("the deck loads"))
        .iter()
        .map(|c| c.name.clone())
        .cycle()
        .take(60)
        .collect();
    let social = Social::found(&cfg.social, 11, &names);
    let town = |stock: Option<Stock>| {
        let mut c = cfg.economy.clone();
        c.stock = stock;
        let mut e = Economy::new(&c, 11);
        for i in 0..names.len() {
            e.open_purse(i, &Household { goods: i % 3 != 0, employed: i % 5 == 1, ..Default::default() });
        }
        (e.anchor, e.supplier) = (Some(0), Some(59));
        e
    };
    let (mut off, mut on) = (
        town(None),
        town(Some(Stock { goods_ppm: GOODS_PPM, priced: true, restock_below_ppm: None, anchor_margin_ppm: None })),
    );
    // Goods short of the opening, at it and past it, so prices move.
    for (i, p) in on.purses.iter_mut().enumerate() {
        if let Some(g) = p.goods.as_mut() {
            g.held = g.opening * (i as u64 % 4) / 2;
        }
    }
    let (mut dropped, mut kept_service, mut repriced) = (0, 0, 0);
    for tick in 1..=300 {
        let (a, b) = (off.open_day(tick, &social, &cfg.social, &[]), on.open_day(tick, &social, &cfg.social, &[]));
        let at_work = |j: usize| on.purses[j].employed && !own_day_of_week(tick);
        let price =
            |seller: usize, amount: u64| (amount as u128 * on.purses[seller].price_ppm as u128 / PPM as u128) as u64;
        for (i, (x, y)) in a.iter().zip(&b).enumerate() {
            assert_eq!(
                (x.income, x.bill, x.cut_began, x.town_bill_due, x.buy_or, x.buy_kind),
                (y.income, y.bill, y.cut_began, y.town_bill_due, y.buy_or, y.buy_kind),
                "household {i} on day {tick}"
            );
            match (x.buy_from, y.buy_from) {
                (Some((j, amount)), Some(got)) => {
                    assert_eq!(got, (j, price(j, amount)), "household {i}'s purchase on day {tick}");
                    repriced += u64::from(got.1 != amount);
                    kept_service += u64::from(y.buy_or.is_some() && (at_work(i) || at_work(j)));
                }
                (Some((j, _)), None) => {
                    assert!(x.buy_or.is_none() && (at_work(i) || at_work(j)), "household {i}'s purchase on day {tick}");
                    dropped += 1;
                }
                (x, y) => assert_eq!(x, y, "household {i}'s purchase on day {tick}"),
            }
            match (x.sell_to, y.sell_to) {
                (Some((j, amount)), Some(got)) => assert_eq!(got, (j, price(i, amount)), "household {i}'s sale"),
                (Some((j, _)), None) => assert!(at_work(i) || at_work(j), "household {i}'s sale on day {tick}"),
                (x, y) => assert_eq!(x, y, "household {i}'s sale on day {tick}"),
            }
            assert!(
                !(y.buy_from
                    .is_some_and(|(j, _)| y.buy_or.is_none() && (at_work(i) || at_work(j)))
                    || y.sell_to.is_some_and(|(j, _)| at_work(i) || at_work(j))),
                "household {i} trades with an employer's day on day {tick}"
            );
        }
        assert_eq!(off.index_ppm, on.index_ppm, "the weather moved on day {tick}");
    }
    assert!(
        dropped > 100 && kept_service > 10 && repriced > 100,
        "{dropped} dropped, {kept_service} services, {repriced} repriced"
    );
}

/// **A sale is supplied as far as its seller's goods and hours go, and the
/// rest is a sale lost** (`Economy::supply`, `World::settle_in_cash`): a goods
/// home whose goods cover half of what it is asked sells that half, its buyer
/// pays for that half and nothing more, the seller's goods are drawn on for
/// it and its day by it, both are told, and the loss is recorded; a home that
/// sells its hours alone, asked two days of its work, sells one.
///
/// Mutations that bite: settle the whole amount whatever the supply; pay the
/// whole amount for the part supplied.
#[test]
fn a_sale_is_supplied_as_far_as_goods_and_hours_go_and_the_rest_is_lost() {
    use edet_civitas::world::stock::{Goods, Short};
    use edet_civitas::world::Lost;

    let (mut world, _) = stocked(false, 0, Vec::new(), &|_| true, &|_| false);
    world.open_tick(1, Vec::new());
    let h = homes(&world, 1, false);
    let (g, b) = (h[0], h[1]);
    let asked = 6_000;
    let q = world.economy.sale_quantity(g, asked);
    let held = goods_of(q) / 2;
    world.economy.purses[g].goods = Some(Goods { held, cost: held, opening: held });
    (world.economy.purses[g].cash, world.economy.purses[b].cash) = (0, 100_000);
    let s = world.economy.supply(g, asked, None);
    assert_eq!(s.short, Some(Short::Goods), "{s:?}");
    assert!(s.amount > 0 && s.amount < asked, "{s:?}");
    draw(&mut world, g, b, true, asked);
    let seen = world.seen_of(g);
    world.run_day(1, g, &[], seen);
    assert_eq!(world.economy.purses[b].cash, 100_000 - s.amount, "the buyer pays for what was supplied");
    assert_eq!(world.economy.purses[g].cash, s.amount);
    assert_eq!(
        world.lost,
        vec![Lost { person: g, buyer: b, seller: g, asked, supplied: s.amount, short: Short::Goods }]
    );
    let part = world.economy.sale_quantity(g, s.amount);
    let goods = world.economy.purses[g].goods.expect("goods");
    assert_eq!(goods.held, held - goods_of(part), "the goods of the part supplied");
    assert_eq!(world.economy.purses[g].sold_today, part, "the hours of the part supplied");
    let told = world.persons[g].news.join("\n");
    let lost = edet_civitas::fmt_minor(asked - s.amount);
    assert!(told.contains(&format!("You had goods for {} of the 60.00", edet_civitas::fmt_minor(s.amount))), "{told}");
    assert!(told.contains(&format!("{lost} is a sale lost")), "{told}");

    // Hours alone: two days' work asked, one sold.
    world.open_tick(2, Vec::new());
    world.economy.purses[g].goods = None;
    let day = world.economy.worth(g, world.economy.full_day(g));
    world.economy.purses[b].cash = 1 << 40;
    draw(&mut world, g, b, true, 2 * day);
    let seen = world.seen_of(g);
    world.run_day(2, g, &[], seen);
    assert!(matches!(world.lost.as_slice(), [l] if l.short == Short::Hours && l.supplied == day), "{:?}", world.lost);
    assert_eq!(world.economy.day_left(g), 0, "the day is sold");
    let told = world.persons[g].news.join("\n");
    assert!(told.contains(&format!("Your day had {} of work left", edet_civitas::fmt_minor(day))), "{told}");
}

/// **A day refills every morning, and an hour not sold is gone**
/// (`Economy::day_left`): a home that sold half its day has half left that
/// day and all of it the next; a day it sold nothing adds nothing to the
/// next, which sells one day's work and no more.
///
/// Mutation that bites: keep a day's sales into the next.
#[test]
fn a_day_refills_and_an_hour_unused_is_gone() {
    use edet_civitas::world::stock::Short;

    let (mut world, _) = stocked(false, 0, Vec::new(), &|_| false, &|_| false);
    world.open_tick(1, Vec::new());
    let h = homes(&world, 1, false);
    let (s, b) = (h[0], h[1]);
    let full = world.economy.full_day(s);
    assert!(full > 0);
    assert_eq!(world.economy.day_left(s), full, "a morning's day is whole");
    let half = world.economy.worth(s, full / 2);
    world.economy.deliver(s, b, half, None);
    let sold = world.economy.sale_quantity(s, half);
    assert_eq!(world.economy.day_left(s), full - sold, "what is sold is gone from the day");
    let whole = world.economy.worth(s, full);
    assert_eq!(world.economy.supply(s, whole, None).short, Some(Short::Hours), "the rest of the day is all it sells");
    world.open_tick(2, Vec::new());
    assert_eq!(world.economy.day_left(s), full, "the next morning's day is whole");
    world.open_tick(3, Vec::new());
    assert_eq!(world.economy.day_left(s), full, "a day not sold adds nothing");
    let two = world.economy.worth(s, 2 * full);
    let got = world.economy.supply(s, two, None);
    assert_eq!(got.short, Some(Short::Hours), "{got:?}");
    assert!(got.amount <= world.economy.worth(s, full), "{got:?}");
}

/// **Only goods a goods home buys of a goods home go into its goods**
/// (`Economy::deliver`): bought of a goods home, the quantity goes into the
/// buyer's goods at what it paid, and the seller's goods give the goods share
/// of it; bought of a home that sells its hours alone, or of the
/// administration, it goes nowhere; a home that sells its hours alone holds
/// none whatever it buys; and the cooperative puts a goods home's sale on its
/// shelves and any other home's into its day's work, and uses what it buys
/// of the administration, its bill. Probe 41's cooperative paid its bill of
/// 223.41 on edet on day 27, and its note read it as work it had bought that
/// day.
///
/// Mutations that bite: put every purchase into the buyer's goods; put a sale
/// to the cooperative into its work whatever the seller; put the
/// administration's sale to it into its work.
#[test]
fn only_goods_a_goods_home_buys_of_a_goods_home_go_into_its_goods() {
    let (mut world, cfg) = stocked(false, 0, Vec::new(), &|_| true, &|_| false);
    world.open_tick(1, Vec::new());
    let h = homes(&world, 1, false);
    let (g1, g2, w) = (h[0], h[1], h[2]);
    let anchor = world.economy.anchor.expect("an anchor");
    let supplier = edet_civitas::world::supplier_index(&cfg);
    world.economy.purses[w].goods = None;
    world.economy.purses[g1].goods = Some(plenty());
    let held = |world: &edet_civitas::world::World, i: usize| world.economy.purses[i].goods.map(|g| (g.held, g.cost));
    let (a1, a2) = (held(&world, g1).expect("goods"), held(&world, g2).expect("goods"));
    let q = world.economy.sale_quantity(g1, 1_000);
    world.economy.deliver(g1, g2, 1_000, None);
    assert_eq!(held(&world, g2), Some((a2.0 + q, a2.1 + 1_000)), "bought of a goods home");
    assert_eq!(held(&world, g1).expect("goods").0, a1.0 - goods_of(q), "the goods share of a sale");
    let b2 = held(&world, g2);
    world.economy.deliver(w, g2, 1_000, None);
    assert_eq!(held(&world, g2), b2, "bought of a home that sells its hours alone");
    world.economy.deliver(supplier, g2, 1_000, None);
    assert_eq!(held(&world, g2), b2, "bought of the administration");
    world.economy.deliver(g1, w, 1_000, None);
    assert_eq!(held(&world, w), None, "a home that sells its hours alone holds no goods");
    assert_eq!(world.economy.purses[anchor].goods, None, "the shelves open empty");
    world.economy.deliver(g1, anchor, 1_000, None);
    assert_eq!(held(&world, anchor), Some((q, 1_000)), "a goods home's sale goes on the shelves");
    assert_eq!(world.economy.purses[anchor].work_today, 0);
    let qw = world.economy.sale_quantity(w, 2_000);
    world.economy.deliver(w, anchor, 2_000, None);
    assert_eq!(world.economy.purses[anchor].work_today, qw, "any other home's into the day's work");
    assert_eq!(held(&world, anchor), Some((q, 1_000)));
    let work = |world: &edet_civitas::world::World| {
        let p = &world.economy.purses[anchor];
        (p.work_today, p.work_cost)
    };
    let before = work(&world);
    world.economy.deliver(supplier, anchor, 3_000, None);
    assert_eq!(work(&world), before, "the administration's sale to it, its bill, is used");
    assert_eq!(held(&world, anchor), Some((q, 1_000)));
}

/// **Prices make and unmake no goods** (`Stock::priced`, `Goods`): goods are a
/// quantity at base prices. A home holding half its opening goods sells at
/// the goods share of half above the town's price, read at the morning and
/// held all day; what it sells is fewer goods for the money, its buyer gets
/// that quantity at what it paid, and the seller's price the next morning is
/// higher for the goods it gave. Days on which the index moves change what
/// the goods sell for and not how many there are.
///
/// Mutations that bite: hold goods at what they cost; count a sale's goods
/// by its money and not its quantity.
#[test]
fn prices_make_and_unmake_no_goods() {
    use edet_civitas::world::economy::PPM;
    use edet_civitas::world::stock::Goods;

    let (mut world, _) = stocked(true, 0, Vec::new(), &|_| true, &|_| false);
    let h = homes(&world, 1, false);
    let (s, b) = (h[0], h[1]);
    let open = 1_000_000;
    world.economy.purses[s].goods = Some(Goods { held: open / 2, cost: 0, opening: open });
    world.open_tick(1, Vec::new());
    let price = world.economy.purses[s].price_ppm;
    assert_eq!(price, PPM + GOODS_PPM / 2, "half the goods, half the goods share above");
    let index = world.economy.index_ppm;
    let amount = 50_000;
    let q = world.economy.sale_quantity(s, amount);
    assert_eq!(q as u128, (amount as u128 * PPM as u128 * PPM as u128).div_ceil(index as u128 * price as u128));
    let at_town = (amount as u128 * PPM as u128 / index as u128) as u64;
    assert!(q < at_town, "{q} at its price, {at_town} at the town's");
    let before = world.economy.purses[b].goods.expect("goods");
    world.economy.deliver(s, b, amount, None);
    let after = world.economy.purses[b].goods.expect("goods");
    assert_eq!((after.held, after.cost), (before.held + q, before.cost + amount), "the quantity, at what was paid");
    assert_eq!(world.economy.purses[s].goods.expect("goods").held, open / 2 - goods_of(q));
    assert_eq!(world.economy.purses[s].price_ppm, price, "the price holds all day");
    world.open_tick(2, Vec::new());
    assert!(world.economy.purses[s].price_ppm > price, "fewer goods, a higher price the next morning");
    let (held, cost) = (after.held, after.cost);
    let worth = world.economy.worth(b, held);
    let mut moved = false;
    for t in 3..=120 {
        world.open_tick(t, Vec::new());
        let g = world.economy.purses[b].goods.expect("goods");
        assert_eq!((g.held, g.cost), (held, cost), "day {t}: goods made or unmade");
        moved |= world.economy.worth(b, held) != worth;
    }
    assert!(moved, "the index never moved in four months");
}

/// The member id of a person who holds an account, as a counterparty is named.
fn member_of(world: &edet_civitas::world::World, i: usize) -> String {
    world.persons[i].member.expect("an account").to_string()
}

/// What a person asks for on edet: a sale to or from `who`, of `amount`, for
/// thirty days.
fn asked(who: &str, side: &str, amount: u64) -> serde_json::Value {
    serde_json::json!({ "counterparty": who, "you_are": side, "amount": edet_civitas::fmt_minor(amount), "days": 30 })
}

/// `person` signs the first request waiting on it, in a session of `tick`,
/// and the session is applied: what its signature came to.
fn sign_first(world: &mut edet_civitas::world::World, tick: u64, person: usize) -> edet_civitas::acts::ActResult {
    use edet_civitas::tools::Day;
    let errors = std::collections::BTreeMap::new();
    let mut day = Day::new(world, &errors, person, tick);
    let offers: serde_json::Value =
        serde_json::from_str(&day.call("offers", &serde_json::json!({})).text).expect("a view");
    let reference = offers["awaiting_me"][0]["ref"].as_str().expect("a request waits").to_string();
    let s = day.call("sign_offer", &serde_json::json!({ "ref": reference }));
    assert!(!s.is_error, "{}", s.text);
    let acts = day.acts.clone();
    let seen = world.seen_of(person);
    world.run_day(tick, person, &acts, seen).pop().expect("a result")
}

/// The references of the requests waiting on `person` in a session of
/// `tick`, as its `offers` tool lists them.
fn awaiting(world: &edet_civitas::world::World, person: usize, tick: u64) -> Vec<String> {
    use edet_civitas::tools::Day;
    let errors = std::collections::BTreeMap::new();
    let mut day = Day::new(world, &errors, person, tick);
    let offers: serde_json::Value =
        serde_json::from_str(&day.call("offers", &serde_json::json!({})).text).expect("a view");
    offers["awaiting_me"]
        .as_array()
        .map(|a| a.iter().filter_map(|o| o["ref"].as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// `person` calls `tool` with `input` in a session of `tick`, and the session
/// is applied: the tool's answer and what the session's acts came to.
fn act(
    world: &mut edet_civitas::world::World,
    tick: u64,
    person: usize,
    tool: &str,
    input: &serde_json::Value,
) -> (edet_civitas::tools::Answer, Vec<edet_civitas::acts::ActResult>) {
    let (mut a, r) = acts(world, tick, person, &[(tool, input.clone())]);
    (a.remove(0), r)
}

/// `person` makes `calls` in one session of `tick`, and the session is
/// applied: each tool's answer and what the session's acts came to.
fn acts(
    world: &mut edet_civitas::world::World,
    tick: u64,
    person: usize,
    calls: &[(&str, serde_json::Value)],
) -> (Vec<edet_civitas::tools::Answer>, Vec<edet_civitas::acts::ActResult>) {
    use edet_civitas::tools::Day;
    let errors = std::collections::BTreeMap::new();
    let mut day = Day::new(world, &errors, person, tick);
    let answers = calls.iter().map(|(tool, input)| day.call(tool, input)).collect();
    let acts = day.acts.clone();
    let seen = world.seen_of(person);
    (answers, world.run_day(tick, person, &acts, seen))
}

/// What `person`'s wallet answers `tool` with `input` in a session of `tick`,
/// the session left unapplied, as a person who closes the wallet on it.
fn answer(
    world: &edet_civitas::world::World,
    tick: u64,
    person: usize,
    tool: &str,
    input: &serde_json::Value,
) -> edet_civitas::tools::Answer {
    let errors = std::collections::BTreeMap::new();
    edet_civitas::tools::Day::new(world, &errors, person, tick).call(tool, input)
}

/// **A sale on edet completes only if its seller can supply it, whole**
/// (`World::sign`): a goods home whose goods cover half of a sale is refused
/// its own offer of it by its wallet, with what it can supply; its buyer's
/// request for it is opened and waits; the seller's signature on it is
/// refused, with what it can supply, and the request still waits; restocked,
/// the same signature completes it, and the goods move.
///
/// Mutation that bites: sign without asking the seller's supply.
#[test]
fn a_sale_on_edet_completes_only_if_its_seller_can_supply_it() {
    use edet_civitas::acts::{Act, ActResult};
    use edet_civitas::world::stock::Goods;

    let (mut world, _) = stocked(false, 0, Vec::new(), &|_| true, &|_| false);
    world.open_tick(1, Vec::new());
    let m = homes(&world, 1, true);
    let (g, b) = (m[0], m[1]);
    let amount = world.economy.worth(g, world.economy.full_day(g)) / 4;
    let q = world.economy.sale_quantity(g, amount);
    let held = goods_of(q) / 2;
    world.economy.purses[g].goods = Some(Goods { held, cost: held, opening: held });

    draw(&mut world, g, b, true, amount);
    let a = answer(&world, 1, g, "offer_sale", &asked(&member_of(&world, b), "seller", amount));
    assert!(a.is_error && a.text.starts_with("You can supply "), "{}", a.text);
    world.persons[g].money.sell_to = None;

    draw(&mut world, b, g, false, amount);
    let ask = asked(&member_of(&world, g), "buyer", amount);
    let (a, r) = act(&mut world, 1, b, "offer_sale", &ask);
    assert!(!a.is_error, "{}", a.text);
    let [ActResult::Opened { digest }] = r.as_slice() else { panic!("{r:?}") };
    let digest = digest.clone();

    // Refused by the seller's wallet, and by the world where a signature
    // reaches it anyway.
    let offers: serde_json::Value =
        serde_json::from_str(&answer(&world, 1, g, "offers", &serde_json::json!({})).text).expect("a view");
    let reference = offers["awaiting_me"][0]["ref"].as_str().expect("the request waits").to_string();
    let a = answer(&world, 1, g, "sign_offer", &serde_json::json!({ "ref": reference }));
    assert!(a.is_error && a.text.contains("not signed: you can supply "), "{}", a.text);
    let seen = world.seen_of(g);
    let r = world.run_day(1, g, &[Act::Sign { digest }], seen);
    assert!(
        matches!(r.as_slice(), [ActResult::Rejected { reason }] if reason.starts_with("not signed: you can supply ")),
        "{r:?}"
    );
    assert_eq!(world.economy.purses[g].goods.expect("goods").held, held, "nothing moved");

    world.economy.purses[g].goods = Some(plenty());
    let before = world.economy.purses[b].goods.expect("goods").held;
    let r = sign_first(&mut world, 1, g);
    assert!(matches!(r, ActResult::Applied { .. }), "{r:?}");
    assert_eq!(world.economy.purses[g].goods.expect("goods").held, plenty().held - goods_of(q));
    assert_eq!(world.economy.purses[b].goods.expect("goods").held, before + q, "into the buyer's goods");
    assert_eq!(world.economy.purses[g].sold_today, q);
}

/// **A standing instruction signs nothing its owner cannot supply**
/// (`World::acceptances`): a goods home trusting a buyer for far more is
/// signed none of its requests while its goods cover none, and of two it
/// covers one and a half of, one; the other waits.
///
/// Mutations that bite: sign by trust alone; ask the supply of each request
/// apart from what the pass already signed.
#[test]
fn a_standing_instruction_signs_nothing_its_owner_cannot_supply() {
    use edet_civitas::acts::ActResult;
    use edet_civitas::world::stock::Goods;
    use serde_json::json;

    let (mut world, _) = stocked(false, 0, Vec::new(), &|_| true, &|_| false);
    world.open_tick(1, Vec::new());
    let m = homes(&world, 1, true);
    let (g, b) = (m[0], m[1]);
    let bm = world.persons[b].member.expect("an account");
    let (a, _) = act(
        &mut world,
        1,
        g,
        "set_instruction",
        &json!({ "kind": "accept_from", "member": bm, "max_amount": "10000.00" }),
    );
    assert!(!a.is_error, "{}", a.text);
    let amount = world.economy.worth(g, world.economy.full_day(g)) / 8;
    let q = world.economy.sale_quantity(g, amount);
    world.economy.purses[g].goods = Some(Goods { held: 0, cost: 0, opening: 1 });
    draw(&mut world, b, g, false, 2 * amount);
    let ask = asked(&member_of(&world, g), "buyer", amount);
    let (a, _) = acts(&mut world, 1, b, &[("offer_sale", ask.clone()), ("offer_sale", ask)]);
    assert!(a.iter().all(|a| !a.is_error), "{:?}", a.iter().map(|a| &a.text).collect::<Vec<_>>());
    let (fired, _) = world.fire_instructions(1);
    assert!(fired.is_empty(), "{fired:?}");
    let held = goods_of(q) * 3 / 2;
    world.economy.purses[g].goods = Some(Goods { held, cost: held, opening: held });
    let (fired, results) = world.fire_instructions(1);
    assert_eq!(fired.len(), 1, "{fired:?}");
    assert!(matches!(results.as_slice(), [ActResult::Applied { .. }]), "{results:?}");
    let (fired, _) = world.fire_instructions(1);
    assert!(fired.is_empty(), "the other waits: {fired:?}");
}

/// **An employed home trades on its own days** (`Household::employed`): on
/// five days of seven its hours are its employer's, so no note carries a
/// trade between it and another home, a service it buys aside; its note says
/// where its hours are and when they are next its own; what it is asked to
/// sell it cannot supply, and its lost sale says why. On the other two days
/// it trades as any home.
///
/// Mutations that bite: keep on an employed home's note, on its employer's
/// days, a trade an earlier day drew; say its hours are its own every day.
#[test]
fn an_employed_home_trades_on_its_own_days() {
    use edet_civitas::world::stock::{own_day_of_week, Short};

    let (mut world, _) = stocked(false, 300_000, Vec::new(), &|_| false, &|_| true);
    let everybody: Vec<usize> = (0..world.persons.len()).collect();
    let (mut own, mut services) = (0, 0);
    for t in 1..=60 {
        world.open_tick(t, everybody.clone());
        for i in homes(&world, t, false) {
            let n = &world.persons[i].money;
            if !own_day_of_week(t) {
                assert!(n.buy_from.is_none() || n.buy_or.is_some(), "day {t}, person {i}: {n:?}");
                assert!(n.sell_to.is_none() && n.town_sales.is_empty(), "day {t}, person {i}: {n:?}");
                services += u64::from(n.buy_or.is_some());
                assert_eq!(world.economy.supply(i, 100, None).short, Some(Short::Hours));
            } else {
                own += u64::from(n.buy_from.is_some_and(|_| n.buy_or.is_none()) || n.sell_to.is_some());
            }
        }
    }
    assert!(own > 20 && services > 5, "{own} trades on own days, {services} services");

    let i = homes(&world, 61, false)[0];
    world.open_tick(61, vec![i]);
    assert!(own_day_of_week(61));
    let note = day_note(&world, i);
    assert!(note.contains("Hours: your hours are your own today, one of your two days in seven;"), "{note}");
    world.open_tick(62, Vec::new());
    world.open_tick(63, vec![i]);
    let note = day_note(&world, i);
    assert!(
        note.contains(
            "Hours: today you are at work for your employer. Your hours are your own two days in seven, \
             next in 5 day(s)."
        ),
        "{note}"
    );
    // A cash sale asked of it on its employer's day is lost, and it is told why.
    let b = homes(&world, 63, false)[1];
    world.economy.purses[b].cash = 1 << 40;
    world.persons[i].money.buy_from = None;
    draw(&mut world, i, b, true, 1_000);
    let seen = world.seen_of(i);
    world.run_day(63, i, &[], seen);
    let told = world.persons[i].news.join("\n");
    assert!(told.contains("Your hours today are your employer's"), "{told}");
}

/// **The cooperative sells only what it holds** (`world::stock`): with
/// nothing bought it can supply nothing, of work or of goods; a member's
/// work it buys is its to sell that day, and gone the next, and it is told
/// at the close how much went unsold; goods it buys stay on its shelves day
/// after day until they are sold.
///
/// Mutations that bite: keep the work it bought past the night; empty its
/// shelves at night; sell work out of its shelves on an order of work.
#[test]
fn the_cooperative_sells_only_what_it_holds() {
    use edet_civitas::world::stock::{Of, Short};

    let (mut world, _) = stocked(false, 0, Vec::new(), &|_| true, &|_| false);
    world.open_tick(1, Vec::new());
    let a = world.economy.anchor.expect("an anchor");
    let h = homes(&world, 1, false);
    let (m, c) = (h[0], h[1]);
    world.economy.purses[m].goods = Some(plenty());
    for of in [Some(Of::Work), Some(Of::Goods), None] {
        let s = world.economy.supply(a, 1_000, of);
        assert_eq!((s.amount, s.short), (0, Some(Short::Held)), "{of:?}");
    }
    world.economy.deliver(m, a, 3_000, Some(Of::Work));
    world.economy.deliver(m, a, 2_000, Some(Of::Goods));
    let work = world.economy.purses[a].work_today;
    let shelves = world.economy.purses[a].goods.expect("shelves").held;
    assert!(work > 0 && shelves > 0);
    assert!(world.economy.supply(a, 3_000, Some(Of::Work)).short.is_none());
    assert_eq!(world.economy.supply(a, 3_001, Some(Of::Work)).short, Some(Short::Held), "work, not its shelves");
    world.economy.deliver(a, c, 1_000, Some(Of::Work));
    let left = world.economy.purses[a].work_today;
    assert_eq!(left, work - world.economy.sale_quantity(a, 1_000));
    assert_eq!(world.economy.purses[a].goods.expect("shelves").held, shelves, "work is sold of work");
    world.close_tick();
    let told = world.persons[a].news.join("\n");
    let gone = edet_civitas::fmt_minor(world.economy.worth(a, left));
    assert!(told.contains(&format!("{gone} of work you bought today was not sold and is gone")), "{told}");
    for t in 2..=10 {
        world.open_tick(t, Vec::new());
        assert_eq!(world.economy.purses[a].work_today, 0, "day {t}: yesterday's work");
        assert_eq!(world.economy.purses[a].goods.expect("shelves").held, shelves, "day {t}: the shelves");
        world.close_tick();
    }
}

/// **An order names a member who can supply it** (`World::pair_orders`): a
/// home that records a service of goods as a purchase from the cooperative
/// opens an order of what its note carried; the next morning the order is
/// paired with the member whose coin for a sale to the cooperative is lowest
/// among those who can supply it whole today and hold goods, never the one
/// who asked, and the member is told; the cooperative's note carries the
/// purchase. A member without goods, or with too few, is passed over; a
/// lower coin is preferred to a lower index; goods the cooperative holds
/// for the order pair it with nobody, and goods it holds for none do not.
/// Recorded by the cooperative and signed by the member, the goods are on
/// its shelves, held for the order; its signature on the request then sells
/// them, nothing is held, and the order is gone the next morning.
///
/// Mutations that bite: pair the lowest index; pair whoever has hours,
/// goods or not; pair the one who asked; pair an order what it holds for it
/// covers; leave an order its shelves cover unpaired; keep an order whose
/// request has left the pool.
#[test]
fn an_order_names_a_member_who_can_supply_it() {
    use edet_civitas::acts::ActResult;
    use edet_civitas::config::ServiceKind;
    use edet_civitas::world::stock::{Goods, Of};
    use edet_civitas::world::World;

    let kind = |name: &str, goods| ServiceKind {
        name: name.into(),
        share_ppm: 500_000,
        min_minor: 1_000,
        max_minor: 3_000,
        goods,
        trades: Vec::new(),
    };
    let kinds = vec![kind("groceries", true), kind("repairs", false)];
    let (mut world, cfg) = stocked(false, 1_000_000, kinds, &|_| true, &|_| false);
    let anchor = world.economy.anchor.expect("an anchor");
    let supplier = edet_civitas::world::supplier_index(&cfg);
    world.open_tick(1, Vec::new());
    let members = homes(&world, 1, true);
    let c = members[0];
    for &i in &members {
        world.economy.purses[i].goods = Some(plenty());
    }
    let amount = 2_000;
    draw(&mut world, c, anchor, false, amount);
    (world.persons[c].money.buy_or, world.persons[c].money.buy_kind) = (Some(supplier), Some(0));
    let ask = asked(&member_of(&world, anchor), "buyer", amount);
    let (a, r) = act(&mut world, 1, c, "offer_sale", &ask);
    assert!(!a.is_error, "{}", a.text);
    let [ActResult::Opened { digest }] = r.as_slice() else { panic!("{r:?}") };
    let digest = digest.clone();
    let o = world.orders.get(&digest).expect("an order").clone();
    assert_eq!((o.person, o.amount, o.kind, o.of, o.day, o.member), (c, amount, Some(0), Of::Goods, 1, None));

    // Who can supply it, by the rule, read off the world as it stands.
    let choose = |w: &World| {
        homes(w, w.tick, true)
            .into_iter()
            .filter(|&i| i != c && w.present(i) && w.persons[i].retired.is_none())
            .filter(|&i| w.economy.purses[i].goods.is_some())
            .filter(|&i| w.economy.own_hours(i) && w.economy.supply(i, amount, Some(Of::Goods)).short.is_none())
            .min_by_key(|&i| (w.economy.purses[i].sells_coin, i))
    };
    world.open_tick(2, Vec::new());
    let first = choose(&world).expect("a member can supply it");
    assert_eq!(world.orders[&digest].member, Some(first));
    assert!(
        world.persons[first]
            .news
            .iter()
            .any(|l| l.starts_with("The cooperative has an order for 20.00 of groceries, your goods, today")),
        "{:?}",
        world.persons[first].news
    );
    let m = &world.persons[anchor].money;
    assert!(m.town_sales.iter().any(|&(i, x, _)| (i, x) == (first, amount)), "{:?}", m.town_sales);

    // The one who asked is never its own supplier, however low its coin.
    world.economy.purses[c].sells_coin = 0;
    world.economy.purses[first].goods = None;
    let second = choose(&world).expect("another member can supply it");
    assert_eq!(world.pair_orders(), vec![(second, amount)]);
    assert_ne!(second, first, "a member without goods");
    // A lower coin before a lower index.
    let last = *members
        .iter()
        .rev()
        .find(|&&i| i != c && i != first && i != second)
        .expect("a member");
    world.economy.purses[last].sells_coin = 0;
    assert_eq!(world.pair_orders(), vec![(last, amount)]);
    // Too few goods for it.
    world.economy.purses[last].goods = Some(Goods { held: 1, cost: 1, opening: 1 });
    assert_eq!(world.pair_orders(), vec![(choose(&world).expect("a member"), amount)]);
    assert_ne!(world.orders[&digest].member, Some(last));
    // Shelves held for no order leave it paired; held for it, they cover it.
    world.economy.purses[anchor].goods = Some(shelves());
    assert_eq!(world.pair_orders(), vec![(choose(&world).expect("a member"), amount)], "held for none");
    world.economy.hold_for(&digest, Of::Goods, amount);
    assert_eq!(world.pair_orders(), Vec::new());
    assert_eq!(world.orders[&digest].member, None);
    world.economy.purses[anchor].goods = None;
    world.economy.orders_held.clear();

    // The next morning's pairing, booked and sold.
    world.open_tick(3, vec![anchor]);
    let p = world.orders[&digest].member.expect("paired");
    assert_eq!(Some(p), choose(&world));
    let ask = asked(&member_of(&world, p), "buyer", amount);
    let (a, r) = act(&mut world, 3, anchor, "offer_sale", &ask);
    assert!(!a.is_error, "{}", a.text);
    let [ActResult::Opened { digest: bought }] = r.as_slice() else { panic!("{r:?}") };
    assert_eq!(world.order_buys.get(bought), Some(&(Of::Goods, digest.clone())));
    let r = sign_first(&mut world, 3, p);
    assert!(matches!(r, ActResult::Applied { .. }), "{r:?}");
    let q = world.economy.sale_quantity(p, amount);
    assert_eq!(world.economy.purses[anchor].goods.map(|g| g.held), Some(q), "on its shelves");
    assert_eq!(world.economy.held_for(&digest), amount, "held for the order");
    let r = sign_first(&mut world, 3, anchor);
    assert!(matches!(r, ActResult::Applied { .. }), "{r:?}");
    assert_eq!(world.economy.purses[anchor].goods.map(|g| g.held), Some(0), "sold");
    assert!(world.economy.orders_held.is_empty(), "{:?}", world.economy.orders_held);
    world.open_tick(4, Vec::new());
    assert!(world.orders.is_empty() && world.order_buys.is_empty(), "{:?} {:?}", world.orders, world.order_buys);
}

/// A stocked town selling groceries, which are goods, and repairs, which are
/// work, where every card's home works with goods, on its first day: the
/// first member's request of `amount` of service kind `kind` to the
/// cooperative is opened, and is an order. The world, the cooperative, the
/// members, the one who asked and the request's digest.
fn ordered(kind: usize, amount: u64) -> (edet_civitas::world::World, usize, Vec<usize>, usize, String) {
    ordered_at(kind, amount, None)
}

/// `ordered`, with the cooperative's margin (`Stock::anchor_margin_ppm`).
fn ordered_at(
    kind: usize,
    amount: u64,
    anchor_margin_ppm: Option<u64>,
) -> (edet_civitas::world::World, usize, Vec<usize>, usize, String) {
    use edet_civitas::acts::ActResult;
    use edet_civitas::config::ServiceKind;

    let of = |name: &str, goods| ServiceKind {
        name: name.into(),
        share_ppm: 500_000,
        min_minor: 1_000,
        max_minor: 3_000,
        goods,
        trades: Vec::new(),
    };
    let kinds = vec![of("groceries", true), of("repairs", false)];
    let (mut world, cfg) = stocked_at(false, 1_000_000, kinds, &|_| true, &|_| false, anchor_margin_ppm);
    let anchor = world.economy.anchor.expect("an anchor");
    let supplier = edet_civitas::world::supplier_index(&cfg);
    world.open_tick(1, Vec::new());
    let members = homes(&world, 1, true);
    let c = members[0];
    for &i in &members {
        world.economy.purses[i].goods = Some(plenty());
    }
    draw(&mut world, c, anchor, false, amount);
    (world.persons[c].money.buy_or, world.persons[c].money.buy_kind) = (Some(supplier), Some(kind));
    let ask = asked(&member_of(&world, anchor), "buyer", amount);
    let (a, r) = act(&mut world, 1, c, "offer_sale", &ask);
    assert!(!a.is_error, "{}", a.text);
    let [ActResult::Opened { digest }] = r.as_slice() else { panic!("{r:?}") };
    assert!(world.orders.contains_key(digest), "an order");
    (world, anchor, members, c, digest.clone())
}

/// The lines of a note that name a request, by its reference.
fn lines_naming(note: &str, digest: &str) -> Vec<String> {
    note.lines().filter(|l| l.contains(&digest[..12])).map(str::to_string).collect()
}

/// **A request alone does not open the cooperative's closing session**
/// (`World::closing_due`): the evening a home's request for repairs reaches
/// it, the cooperative holds nothing for it and has no session for it; the
/// next morning the order is paired and it has none yet; once the paired
/// member signs the purchase the cooperative recorded, it holds the work
/// and has its session.
///
/// Mutation that bites: a closing session for a request that arrived today.
#[test]
fn a_request_alone_does_not_open_the_cooperatives_closing_session() {
    use edet_civitas::acts::ActResult;

    let amount = 2_000;
    let (mut world, anchor, _, _, digest) = ordered(1, amount);
    assert!(world.notified_today().contains(&anchor), "the request arrived today");
    assert!(!world.closing_due(anchor), "a request alone");
    world.open_tick(2, vec![anchor]);
    let p = world.orders[&digest].member.expect("paired");
    assert!(!world.closing_due(anchor), "paired, nothing bought");
    let ask = asked(&member_of(&world, p), "buyer", amount);
    let (a, r) = act(&mut world, 2, anchor, "offer_sale", &ask);
    assert!(!a.is_error, "{}", a.text);
    assert!(matches!(r.as_slice(), [ActResult::Opened { .. }]), "{r:?}");
    let r = sign_first(&mut world, 2, p);
    assert!(matches!(r, ActResult::Applied { .. }), "{r:?}");
    assert!(world.economy.purses[anchor].work_today > 0, "the work is its");
    assert!(world.closing_due(anchor), "it holds the work");
}

/// **The cooperative reads by reference only the orders it can act on
/// today, each once, with how it is paid and what stands between it and the
/// sale** (`prompt::day_note`): the evening it is asked, its closing note
/// names the order nowhere and counts it among the orders waiting for a
/// member; the next morning its note lists it once, among its orders and not
/// again among its offers, with how the request would be paid and the member
/// paired with it, whose purchase is on its note to record and whose goods
/// are then its to sell to the one who asked; with no member able to supply
/// it, it is counted again and named nowhere, among its offers neither; with
/// goods held for it that cover it, it is listed, saying that they do. Probe 36's
/// cooperative, shown every order with a line saying the next morning's
/// note names a member, declined four of six as orders it could not serve
/// that day.
///
/// Mutations that bite: list an order it cannot act on; leave the count
/// out; list an order among the offers as well when no order is listed;
/// leave out how it is paid; leave out who supplies it.
#[test]
fn the_cooperative_reads_by_reference_only_the_orders_it_can_act_on() {
    use edet_civitas::prompt::notified_note;

    let amount = 2_000;
    let waits = "1 order(s) wait for a member who can supply them: the morning one can, your note names that member \
                 beside the order.\n";
    let (mut world, anchor, members, c, digest) = ordered(0, amount);
    let evening = notified_note(&world, anchor);
    assert_eq!(lines_naming(&evening, &digest), Vec::<String>::new(), "{evening}");
    assert!(evening.contains(waits), "{evening}");

    world.open_tick(2, vec![anchor]);
    let p = world.orders[&digest].member.expect("paired");
    let note = day_note(&world, anchor);
    let lines = lines_naming(&note, &digest);
    assert_eq!(lines.len(), 1, "{note}");
    assert!(note.contains("Orders waiting for your signature:\n"), "{note}");
    assert!(!note.contains(" order(s) wait for a member"), "{note}");
    assert!(lines[0].contains(" As it stands: "), "{}", lines[0]);
    let paired = format!(
        "An order of groceries, since day {}: {} has the goods for it today: your purchase of 20.00 of their goods is \
         on your note to record, and once they sign it the goods are yours to sell to {} before the day ends.",
        world.genesis_epoch + 1,
        world.name_of(p),
        world.name_of(c)
    );
    assert!(lines[0].contains(&paired), "{}", lines[0]);

    for &i in &members {
        world.economy.purses[i].goods = None;
    }
    assert_eq!(world.pair_orders(), Vec::new());
    let note = day_note(&world, anchor);
    assert_eq!(lines_naming(&note, &digest), Vec::<String>::new(), "{note}");
    assert!(note.contains(waits), "{note}");

    world.economy.purses[anchor].goods = Some(shelves());
    world.economy.hold_for(&digest, edet_civitas::world::stock::Of::Goods, amount);
    assert_eq!(world.pair_orders(), Vec::new());
    let lines = lines_naming(&day_note(&world, anchor), &digest);
    let held = "what you hold covers it, and the request waits for your signature.";
    assert!(lines[0].contains(held), "{}", lines[0]);
}

/// **Once the member paired with an order signs the cooperative's purchase,
/// the cooperative reads that what it holds covers the order**
/// (`prompt::day_note`): before the signature its closing note says the work
/// is its once the member signs; after it, with the pairing standing for the
/// rest of the day and the work held for the order, the note says what it
/// holds covers it, and no longer that the member has to sign. Probe 40's
/// cooperative, told at its closing session on days 34 and 60 that the work
/// would be its once the member signed, when the member had, left both
/// orders unsold, and the work it held for them was gone at night.
///
/// Mutation that bites: say the pairing whether or not what is held covers
/// the order.
#[test]
fn once_the_paired_member_signs_the_cooperative_reads_that_it_holds_the_supply() {
    use edet_civitas::acts::ActResult;
    use edet_civitas::prompt::notified_note;

    let amount = 2_000;
    let (mut world, anchor, _, c, digest) = ordered(1, amount);
    world.open_tick(2, vec![anchor]);
    let p = world.orders[&digest].member.expect("paired");
    let ask = asked(&member_of(&world, p), "buyer", amount);
    let (a, r) = act(&mut world, 2, anchor, "offer_sale", &ask);
    assert!(!a.is_error, "{}", a.text);
    assert!(matches!(r.as_slice(), [ActResult::Opened { .. }]), "{r:?}");
    let pending = format!("once they sign it the work is yours to sell to {} before the day ends.", world.name_of(c));
    let lines = lines_naming(&notified_note(&world, anchor), &digest);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains(&pending), "{}", lines[0]);

    let r = sign_first(&mut world, 2, p);
    assert!(matches!(r, ActResult::Applied { .. }), "{r:?}");
    assert_eq!(world.orders[&digest].member, Some(p), "the pairing stands for the day");
    assert_eq!(world.economy.held_for(&digest), amount, "the work is held for the order");
    let lines = lines_naming(&notified_note(&world, anchor), &digest);
    assert_eq!(lines.len(), 1, "{lines:?}");
    let held = "what you hold covers it, and the request waits for your signature.";
    assert!(lines[0].contains(held), "{}", lines[0]);
    assert!(!lines[0].contains("once they sign it"), "{}", lines[0]);
}

/// **An order is paired only with a member whose trade supplies it**
/// (`ServiceKind::trades`): repairs supplied by one trade are paired with
/// that trade's member of lowest coin, and never with a lower coin of
/// another trade; the member is told the order's kind, and the cooperative
/// reads which trade the member is of; with no member of the trade able to
/// supply it today, it is paired with nobody, and the cooperative's note
/// counts it among the orders waiting for a member and names it nowhere.
///
/// Mutations that bite: pair a member of any trade; leave the kind out of
/// the member's news.
#[test]
fn an_order_is_paired_only_with_a_member_whose_trade_supplies_it() {
    use edet_civitas::world::stock::Of;
    use edet_civitas::world::World;

    let amount = 2_000;
    let (mut world, anchor, members, c, digest) = ordered(1, amount);
    world.open_tick(2, vec![anchor]);
    let card = |w: &World, i: usize| w.persons[i].card_name.clone();
    // A trade neither of the one who asked nor of the member any trade's
    // order is paired with.
    let any = world.orders[&digest].member.expect("paired with any trade");
    let trade = members
        .iter()
        .map(|&i| card(&world, i))
        .find(|t| *t != card(&world, any) && *t != card(&world, c))
        .expect("another trade");
    world.cfg.social.service_kinds[1].trades = vec![trade.clone()];
    let of_trade = |w: &World| {
        members
            .iter()
            .copied()
            .filter(|&i| card(w, i) == trade && w.economy.supply(i, amount, Some(Of::Work)).short.is_none())
            .min_by_key(|&i| (w.economy.purses[i].sells_coin, i))
    };
    let m = of_trade(&world).expect("a member of the trade");
    assert_eq!(world.pair_orders(), vec![(m, amount)]);
    let told = "The cooperative has an order for 20.00 of repairs, your work, today";
    assert!(world.persons[m].news.iter().any(|l| l.starts_with(told)), "{:?}", world.persons[m].news);
    let article = match trade.starts_with(['a', 'e', 'i', 'o', 'u']) {
        true => "an",
        false => "a",
    };
    let lines = lines_naming(&day_note(&world, anchor), &digest);
    let named = format!("{}, {article} {trade}, has the hours for it today", world.name_of(m));
    assert!(lines[0].contains(&named), "{}", lines[0]);

    for &i in &members {
        if card(&world, i) == trade {
            world.economy.purses[i].sold_today = u64::MAX;
        }
    }
    assert_eq!(world.pair_orders(), Vec::new());
    let note = day_note(&world, anchor);
    assert_eq!(lines_naming(&note, &digest), Vec::<String>::new(), "{note}");
    assert!(note.contains("1 order(s) wait for a member who can supply them"), "{note}");
}

/// **The cooperative sells what it bought at what it paid**
/// (`Economy::held_cost`): the member paired with an order sells it the
/// order's goods, or its work, at a price above the cooperative's, and the
/// cooperative's signature on the order is applied, for what it paid covers
/// the order, and sells all it held. Probe 36's cooperative was refused an
/// order of 47.68 it had bought the goods for at 47.68: held at its own
/// price, 1.000000, against the print shop's 1.028307, they were worth 46.37.
///
/// Mutations that bite: value the cooperative's holdings at its own price;
/// leave what it paid for work out of what it holds.
#[test]
fn the_cooperative_sells_what_it_bought_at_what_it_paid() {
    use edet_civitas::acts::ActResult;
    use edet_civitas::world::stock::Of;

    let amount = 2_000;
    for (kind, of) in [(0, Of::Goods), (1, Of::Work)] {
        let (mut world, anchor, _, _, digest) = ordered(kind, amount);
        world.open_tick(2, vec![anchor]);
        let p = world.orders[&digest].member.expect("paired");
        world.economy.purses[p].price_ppm = 1_028_307;
        assert!(
            world.economy.sale_quantity(p, amount) < world.economy.sale_quantity(anchor, amount),
            "{of:?}: bought above its price"
        );
        let ask = asked(&member_of(&world, p), "buyer", amount);
        let (a, r) = act(&mut world, 2, anchor, "offer_sale", &ask);
        assert!(!a.is_error, "{}", a.text);
        assert!(matches!(r.as_slice(), [ActResult::Opened { .. }]), "{r:?}");
        let r = sign_first(&mut world, 2, p);
        assert!(matches!(r, ActResult::Applied { .. }), "{of:?}: {r:?}");
        assert_eq!(world.economy.held_cost(anchor, Some(of)), amount, "{of:?}: what it paid");
        let r = sign_first(&mut world, 2, anchor);
        assert!(matches!(r, ActResult::Applied { .. }), "{of:?}: {r:?}");
        assert_eq!(world.economy.held_cost(anchor, None), 0, "{of:?}: all of it sold");
        let p = &world.economy.purses[anchor];
        assert_eq!((p.goods.map_or(0, |g| g.held), p.work_today), (0, 0), "{of:?}: nothing left");
    }
}

/// **A sale of the cooperative's takes of what it holds the share of their
/// cost it is** (`Economy::deliver`): of shelves of 1,945 that cost 20.00, a
/// sale of 15.00 leaves 5.00 of cost and 486, the share taken rounded up so
/// that what is left costs no more than it holds; a sale of more than it paid
/// is short by the rest; an order the cost of what it holds for it covers is
/// paired with nobody; its work is sold before its shelves, at what it paid;
/// and what it paid for its work is gone with it at night.
///
/// Mutations that bite: take the goods at the cooperative's own price; round
/// the share taken down; keep the work's cost overnight.
#[test]
fn a_sale_of_the_cooperatives_takes_the_share_of_cost_it_is() {
    use edet_civitas::world::stock::{Goods, Of, Short};

    let (mut world, anchor, _, c, digest) = ordered(0, 2_000);
    let shelf = |held, cost| Some(Goods { held, cost, opening: 0 });
    world.economy.purses[anchor].goods = shelf(1_945, 2_000);
    assert_eq!(world.economy.supply(anchor, 2_000, Some(Of::Goods)).short, None);
    let s = world.economy.supply(anchor, 2_001, Some(Of::Goods));
    assert_eq!((s.amount, s.short), (2_000, Some(Short::Held)));
    world.economy.hold_for(&digest, Of::Goods, 2_000);
    assert_eq!(world.pair_orders(), Vec::new());
    assert_eq!(world.orders[&digest].member, None, "what it holds for it covers it");
    world.economy.orders_held.clear();

    let e = &mut world.economy;
    e.deliver(anchor, c, 1_500, Some(Of::Goods));
    assert_eq!(e.purses[anchor].goods, shelf(486, 500));
    (e.purses[anchor].work_today, e.purses[anchor].work_cost) = (970, 1_000);
    e.deliver(anchor, c, 1_200, None);
    assert_eq!((e.purses[anchor].work_today, e.purses[anchor].work_cost), (0, 0), "its work first");
    assert_eq!(e.purses[anchor].goods, shelf(291, 300), "then its shelves");

    (e.purses[anchor].work_today, e.purses[anchor].work_cost) = (970, 1_000);
    world.open_tick(2, Vec::new());
    assert_eq!(world.economy.purses[anchor].work_cost, 0, "gone at night");
}

/// **The cooperative's signature on an order it cannot supply yet waits for
/// the supply** (`ActResult::Kept`, `World::kept_signs`): given in the
/// session it records the purchase from the member paired with the order,
/// before the member can sign, it is kept, not refused, and the session
/// keeps the act; the standing instructions give nothing while the member
/// has not signed, and once it has they give it, the order is sold, nothing
/// is left kept or held, and the cooperative is told its kept signature was
/// given; for goods and for work alike. Probe 37's cooperative was refused
/// that signature and declined the order.
///
/// Mutations that bite: refuse it as before; never give a kept signature;
/// give it before what it holds covers the order.
#[test]
fn the_cooperatives_signature_on_an_order_waits_for_what_it_is_of() {
    use edet_civitas::acts::{Act, ActResult};

    let amount = 2_000;
    for kind in [0, 1] {
        let (mut world, anchor, _, _, digest) = ordered(kind, amount);
        world.open_tick(2, vec![anchor]);
        let p = world.orders[&digest].member.expect("paired");
        let ask = asked(&member_of(&world, p), "buyer", amount);
        let (a, r) = act(&mut world, 2, anchor, "offer_sale", &ask);
        assert!(!a.is_error, "{}", a.text);
        assert!(matches!(r.as_slice(), [ActResult::Opened { .. }]), "{r:?}");
        let (a, r) = act(&mut world, 2, anchor, "sign_offer", &serde_json::json!({ "ref": &digest[..12] }));
        assert!(!a.is_error && a.text.starts_with("kept: "), "{kind}: {}", a.text);
        assert_eq!(r, vec![ActResult::Kept { digest: digest.clone() }]);
        assert!(world.kept_signs.contains(&digest), "{kind}: kept");

        let (fired, _) = world.fire_instructions(2);
        assert!(fired.iter().all(|(i, _)| *i != anchor), "{kind}: nothing to give yet: {fired:?}");
        let r = sign_first(&mut world, 2, p);
        assert!(matches!(r, ActResult::Applied { .. }), "{r:?}");
        let (fired, results) = world.fire_instructions(2);
        let given: Vec<_> = fired.iter().zip(&results).filter(|((i, _), _)| *i == anchor).collect();
        assert!(
            matches!(given.as_slice(), [((_, Act::Sign { digest: d }), ActResult::Applied { .. })] if *d == digest),
            "{kind}: {given:?}"
        );
        assert!(world.kept_signs.is_empty(), "{kind}: given");
        assert_eq!(world.economy.held_cost(anchor, None), 0, "{kind}: sold");
        let news = &world.persons[anchor].news;
        assert!(news.iter().any(|l| l.starts_with("Your kept signature was given")), "{kind}: {news:?}");
    }
}

/// **A kept signature not given by the close is dropped, and the order
/// waits** (`World::kept_gone`): the cooperative signs an order nobody has
/// supplied it, its signature is kept, nothing gives it, and at the close it
/// is dropped and the cooperative is told the order still waits; the next
/// morning the order is in the pool and paired again.
///
/// Mutations that bite: keep it past the close; leave the cooperative
/// untold.
#[test]
fn a_kept_signature_not_given_by_the_close_is_dropped_and_the_order_waits() {
    use edet_civitas::acts::ActResult;

    let (mut world, anchor, _, c, digest) = ordered(1, 2_000);
    world.open_tick(2, vec![anchor]);
    let (_, r) = act(&mut world, 2, anchor, "sign_offer", &serde_json::json!({ "ref": &digest[..12] }));
    assert_eq!(r, vec![ActResult::Kept { digest: digest.clone() }]);
    let (fired, _) = world.fire_instructions(2);
    assert!(fired.iter().all(|(i, _)| *i != anchor), "{fired:?}");
    world.close_tick();
    assert!(world.kept_signs.is_empty(), "dropped");
    let told = format!("Your signature on {}'s order of repairs (ref {}) waited", world.name_of(c), &digest[..12]);
    let news = &world.persons[anchor].news;
    assert!(news.iter().any(|l| l.starts_with(&told)), "{news:?}");
    world.open_tick(3, vec![anchor]);
    assert!(world.orders[&digest].member.is_some(), "it waits, paired again");
}

/// **What the cooperative bought for an order is sold to that order alone**
/// (`Economy::orders_held`, `Economy::supply_order`): two homes' orders of
/// one kind wait, the older with nothing bought for it; the cooperative
/// records the purchase from the member paired with the newer and signs both
/// requests, each kept; once that member signs, what it bought is held for
/// the newer order, and for no sale of anything else; the standing
/// instructions, one of them accepting the older order's customer, give the
/// newer order's signature alone, the older's stays kept, and nothing is
/// left held; for goods and for work alike, with the instruction and
/// without. Goods bought for an order the cooperative then declines are held
/// for it until the next morning finds it gone, and for none after. Probe
/// 39's cooperative bought 119.23 of a print shop's hours for one member's
/// subscription, sold 116.05 of them as two childcare orders and another
/// subscription, and declined the order they were bought for.
///
/// Mutations that bite: give a kept signature out of whatever is held; let
/// a standing instruction sign an order out of whatever is held; read an
/// order's sale against what is held for no order; hold nothing for the
/// order a purchase was for; leave what an order's sale took held; keep
/// goods held for an order that has left the pool.
#[test]
fn what_the_cooperative_bought_for_an_order_is_sold_to_that_order_alone() {
    use edet_civitas::acts::{Act, ActResult};
    use edet_civitas::world::stock::{Of, Short};

    let amount = 2_000;
    for (kind, of) in [(0, Of::Goods), (1, Of::Work)] {
        for instructed in [false, true] {
            let case = format!("{of:?}, instructed {instructed}");
            let (mut world, anchor, members, c, older) = ordered(kind, amount);
            let supplier = world.economy.supplier.expect("a supplier");
            world.open_tick(2, Vec::new());
            let d = members[1];
            draw(&mut world, d, anchor, false, amount);
            (world.persons[d].money.buy_or, world.persons[d].money.buy_kind) = (Some(supplier), Some(kind));
            let ask = asked(&member_of(&world, anchor), "buyer", amount);
            let (a, r) = act(&mut world, 2, d, "offer_sale", &ask);
            assert!(!a.is_error, "{case}: {}", a.text);
            let [ActResult::Opened { digest: newer }] = r.as_slice() else { panic!("{case}: {r:?}") };
            let newer = newer.clone();

            // The older order's customer can supply neither order, so no sale
            // to them repays what the cooperative buys, which no instruction
            // signs.
            (world.economy.purses[c].goods, world.economy.purses[c].employed) = (None, true);
            world.open_tick(3, vec![anchor]);
            let p = world.orders[&newer].member.expect("paired");
            assert_ne!(p, c, "{case}");
            let ask = asked(&member_of(&world, p), "buyer", amount);
            let (a, _) = act(&mut world, 3, anchor, "offer_sale", &ask);
            assert!(!a.is_error, "{case}: {}", a.text);
            for o in [&older, &newer] {
                let (_, r) = act(&mut world, 3, anchor, "sign_offer", &serde_json::json!({ "ref": &o[..12] }));
                assert_eq!(r, vec![ActResult::Kept { digest: o.clone() }], "{case}");
            }
            if instructed {
                let them = world.persons[c].member.expect("an account");
                let set = serde_json::json!({ "kind": "accept_from", "member": them, "max_amount": "1000" });
                let (a, _) = act(&mut world, 3, anchor, "set_instruction", &set);
                assert!(!a.is_error, "{case}: {}", a.text);
            }
            let r = sign_first(&mut world, 3, p);
            assert!(matches!(r, ActResult::Applied { .. }), "{case}: {r:?}");
            assert_eq!(world.economy.held_for(&newer), amount, "{case}: held for the newer order");
            assert_eq!(world.economy.held_for(&older), 0, "{case}");
            assert_eq!(world.economy.supply(anchor, 1, Some(of)).short, Some(Short::Held), "{case}: held for none");

            let (fired, results) = world.fire_instructions(3);
            let given: Vec<_> = fired.iter().zip(&results).filter(|((i, _), _)| *i == anchor).collect();
            assert!(
                matches!(given.as_slice(), [((_, Act::Sign { digest }), ActResult::Applied { .. })] if *digest == newer),
                "{case}: {given:?}"
            );
            let named = |a: &Act| matches!(a, Act::Sign { digest } if *digest == older);
            assert!(fired.iter().all(|(_, a)| !named(a)), "{case}: nothing acts on the older: {fired:?}");
            assert!(world.kept_signs.contains(&older), "{case}: the older waits");
            assert!(world.economy.orders_held.is_empty(), "{case}: {:?}", world.economy.orders_held);
            assert_eq!(world.economy.held_cost(anchor, None), 0, "{case}: sold");
            if of == Of::Work || instructed {
                continue;
            }

            // Goods bought for the older order, which the cooperative then
            // declines: held for it until the next morning finds it gone.
            world.close_tick();
            world.open_tick(4, vec![anchor]);
            let q = world.orders[&older].member.expect("paired again");
            let ask = asked(&member_of(&world, q), "buyer", amount);
            let (a, _) = act(&mut world, 4, anchor, "offer_sale", &ask);
            assert!(!a.is_error, "{}", a.text);
            let r = sign_first(&mut world, 4, q);
            assert!(matches!(r, ActResult::Applied { .. }), "{r:?}");
            assert_eq!(world.economy.held_for(&older), amount);
            let (_, r) = act(&mut world, 4, anchor, "decline_offer", &serde_json::json!({ "ref": &older[..12] }));
            assert_eq!(r, vec![ActResult::Declined { digest: older.clone() }]);
            world.close_tick();
            world.open_tick(5, vec![anchor]);
            assert!(world.economy.orders_held.is_empty(), "{:?}", world.economy.orders_held);
            assert!(world.economy.supply(anchor, amount, Some(Of::Goods)).short.is_none(), "held for none");
        }
    }
}

/// **The cooperative's decline of an order withdraws its purchase for it**
/// (`World::withdraw_buys`): two orders of repairs wait, each paired with a
/// member; in one session the cooperative records the purchase from both and
/// declines the older order. The older's purchase leaves the pool with it,
/// and its member has no request to sign; the newer's waits, and once its
/// member signs it what it bought is held for the newer order. Probe 40's
/// cooperative recorded every purchase on its note, then declined an order
/// it had just bought for, five times in 71 days: each member signed in the
/// round after, and 309.53 of work was bought and gone at night.
///
/// Mutations that bite: decline the order alone; withdraw every purchase.
#[test]
fn the_cooperatives_decline_of_an_order_withdraws_its_purchase_for_it() {
    use edet_civitas::acts::ActResult;
    use edet_civitas::tools::Day;

    let amount = 2_000;
    let (mut world, anchor, members, _, older) = ordered(1, amount);
    let supplier = world.economy.supplier.expect("a supplier");
    world.open_tick(2, Vec::new());
    let d = members[1];
    draw(&mut world, d, anchor, false, amount);
    (world.persons[d].money.buy_or, world.persons[d].money.buy_kind) = (Some(supplier), Some(1));
    let ask = asked(&member_of(&world, anchor), "buyer", amount);
    let (a, r) = act(&mut world, 2, d, "offer_sale", &ask);
    assert!(!a.is_error, "{}", a.text);
    let [ActResult::Opened { digest: newer }] = r.as_slice() else { panic!("{r:?}") };
    let newer = newer.clone();
    world.close_tick();
    world.open_tick(3, vec![anchor]);
    let (p_old, p_new) = (
        world.orders[&older].member.expect("the older paired"),
        world.orders[&newer].member.expect("the newer paired"),
    );

    let errors = std::collections::BTreeMap::new();
    let mut day = Day::new(&world, &errors, anchor, 3);
    for p in [p_old, p_new] {
        let t = day.call("offer_sale", &asked(&member_of(&world, p), "buyer", amount));
        assert!(!t.is_error, "{}", t.text);
    }
    let t = day.call("decline_offer", &serde_json::json!({ "ref": &older[..12] }));
    assert!(!t.is_error, "{}", t.text);
    let acts = day.acts.clone();
    let seen = world.seen_of(anchor);
    let r = world.run_day(3, anchor, &acts, seen);
    use ActResult::{Declined, Opened};
    let [Opened { digest: bought_old }, Opened { digest: bought_new }, Declined { .. }] = r.as_slice() else {
        panic!("{r:?}")
    };
    let (bought_old, bought_new) = (bought_old.clone(), bought_new.clone());
    assert_eq!(world.order_buys.get(&bought_old).map(|(_, o)| o), Some(&older), "recorded for the older");

    assert!(!awaiting(&world, p_old, 3).contains(&bought_old[..12].to_string()), "withdrawn with the order");
    assert!(awaiting(&world, p_new, 3).contains(&bought_new[..12].to_string()), "the newer's waits");
    let r = sign_first(&mut world, 3, p_new);
    assert!(matches!(r, ActResult::Applied { .. }), "{r:?}");
    assert_eq!(world.economy.held_for(&newer), amount, "held for the newer order");
    assert_eq!(world.economy.held_for(&older), 0, "nothing for the declined one");
}

/// **An order leaving the pool takes the purchases recorded for it with it**
/// (`World::withdraw_buys`): an order of groceries is paired, and the
/// cooperative records the purchase from the member, who does not sign it.
/// Served out of a later purchase, declined by its customer, or left until
/// its window closes, the order leaves the pool and the first purchase with
/// it: its member has no request to sign, and a signature finds none. In
/// probe 40 a customer withdrew an order of 498.29 of hired work on day 15,
/// and the member signed the cooperative's purchase for it after; the
/// cooperative bought 293.51 of furniture from a member on day 67, the next
/// morning paired the order with another member, whose sale served it on day
/// 68, and the first member signed on day 76, the cooperative owing for goods
/// no order was waiting on.
///
/// Mutations that bite: no withdrawal when the order is served; none when its
/// customer declines it; none when the morning finds its window closed.
#[test]
fn an_order_leaving_the_pool_takes_the_purchases_recorded_for_it_with_it() {
    use edet_civitas::acts::{Act, ActResult};

    let amount = 2_000;
    for exit in ["served", "declined by its customer", "its window closed"] {
        let (mut world, anchor, _, c, order) = ordered(0, amount);
        world.close_tick();
        world.open_tick(2, vec![anchor]);
        let p = world.orders[&order].member.expect("paired");
        let ask = asked(&member_of(&world, p), "buyer", amount);
        let (a, r) = act(&mut world, 2, anchor, "offer_sale", &ask);
        assert!(!a.is_error, "{exit}: {}", a.text);
        let [ActResult::Opened { digest: first }] = r.as_slice() else { panic!("{exit}: {r:?}") };
        let first = first.clone();
        assert_eq!(world.order_buys.get(&first).map(|(_, o)| o), Some(&order), "{exit}: recorded for the order");
        let tick = match exit {
            "served" => {
                world.close_tick();
                world.open_tick(3, vec![anchor]);
                assert!(awaiting(&world, p, 3).contains(&first[..12].to_string()), "waits beside the order");
                let q = world.orders[&order].member.expect("paired again");
                let ask = asked(&member_of(&world, q), "buyer", amount);
                let (a, r) = act(&mut world, 3, anchor, "offer_sale", &ask);
                assert!(!a.is_error, "{}", a.text);
                let [ActResult::Opened { digest: second }] = r.as_slice() else { panic!("{r:?}") };
                let (_, r) = act(&mut world, 3, q, "sign_offer", &serde_json::json!({ "ref": &second[..12] }));
                assert!(matches!(r.as_slice(), [ActResult::Applied { .. }]), "{r:?}");
                let (_, r) = act(&mut world, 3, anchor, "sign_offer", &serde_json::json!({ "ref": &order[..12] }));
                assert!(matches!(r.as_slice(), [ActResult::Applied { .. }]), "served: {r:?}");
                3
            }
            "declined by its customer" => {
                let (_, r) = act(&mut world, 2, c, "decline_offer", &serde_json::json!({ "ref": &order[..12] }));
                assert!(matches!(r.as_slice(), [ActResult::Declined { .. }]), "{r:?}");
                2
            }
            _ => {
                world.close_tick();
                let lapse = world.orders[&order].not_after_epoch + 1 - world.genesis_epoch;
                for t in 3..lapse {
                    world.open_tick(t, Vec::new());
                    world.close_tick();
                }
                world.open_tick(lapse, Vec::new());
                assert!(!world.orders.contains_key(&order), "its window closed");
                lapse
            }
        };
        assert!(!awaiting(&world, p, tick).contains(&first[..12].to_string()), "{exit}: withdrawn with the order");
        let seen = world.seen_of(p);
        let late = world.run_day(tick, p, &[Act::Sign { digest: first.clone() }], seen);
        assert!(matches!(late.as_slice(), [ActResult::Rejected { .. }]), "{exit}: {late:?}");
    }
}

/// **A purchase recorded for an order that has already left the pool leaves
/// with it** (`World::mark_order`, `World::withdraw_buys`): an order of
/// groceries is paired with a member in the morning and leaves the pool,
/// declined by its customer or by the cooperative; after it, the same day,
/// the cooperative records the purchase its note still names. The purchase is withdrawn as it is
/// recorded: its member has no request to sign, a signature finds none, and
/// nothing is held for the order. In probe 41 a customer withdrew an order
/// of 730.84 of hired work on day 17; the cooperative then recorded its
/// purchase of 664.40 from the member paired that morning, who signed it,
/// and the cooperative owed for work no order was waiting on.
///
/// Mutation that bites: mark the purchase without asking whether its order
/// still waits.
#[test]
fn a_purchase_recorded_for_an_order_that_has_left_leaves_with_it() {
    use edet_civitas::acts::{Act, ActResult};

    let amount = 2_000;
    for exit in ["declined by its customer", "declined by the cooperative"] {
        let (mut world, anchor, _, c, order) = ordered(0, amount);
        world.close_tick();
        world.open_tick(2, vec![anchor]);
        let p = world.orders[&order].member.expect("paired");
        let ask = asked(&member_of(&world, p), "buyer", amount);
        let refer = serde_json::json!({ "ref": &order[..12] });
        let r = match exit {
            "declined by its customer" => {
                let (_, r) = act(&mut world, 2, c, "decline_offer", &refer);
                assert!(matches!(r.as_slice(), [ActResult::Declined { .. }]), "{r:?}");
                let (a, r) = act(&mut world, 2, anchor, "offer_sale", &ask);
                assert!(!a.is_error, "{}", a.text);
                r
            }
            _ => {
                let (a, mut r) = acts(&mut world, 2, anchor, &[("decline_offer", refer), ("offer_sale", ask)]);
                for a in &a {
                    assert!(!a.is_error, "{exit}: {}", a.text);
                }
                let declined = r.remove(0);
                assert!(matches!(declined, ActResult::Declined { .. }), "{exit}: {declined:?}");
                r
            }
        };
        let [ActResult::Opened { digest: late }] = r.as_slice() else { panic!("{exit}: {r:?}") };
        assert_eq!(world.order_buys.get(late).map(|(_, o)| o), Some(&order), "{exit}: recorded for the order");
        assert!(!awaiting(&world, p, 2).contains(&late[..12].to_string()), "{exit}: withdrawn as it is recorded");
        let seen = world.seen_of(p);
        let signed = world.run_day(2, p, &[Act::Sign { digest: late.clone() }], seen);
        assert!(matches!(signed.as_slice(), [ActResult::Rejected { .. }]), "{exit}: {signed:?}");
        assert_eq!(world.economy.held_for(&order), 0, "{exit}: nothing held for it");
    }
}

/// **The cooperative sells above what it paid, by its margin**
/// (`Stock::anchor_margin_ppm`, `Economy::anchor_cost`): at 10%, a home's
/// order of repairs for 22.00 is paired the next morning with a member, and
/// the cooperative's note carries the purchase from them at 20.00, which the
/// member is told, and says it sells at 10% above what it pays. Booked and
/// signed, the 20.00 is held for the order, and the order's sale of 22.00
/// takes all of it and nothing of its shelves: the customer owes the
/// cooperative 22.00 and the cooperative owes the member 20.00. Probe 40's
/// cooperative sold at what it paid; 41 of its customers' IOUs to it were in
/// default at day 90, and from day 85 it was in default on eight of its own.
///
/// Mutations that bite: the purchase at the order's amount; its line on the
/// cooperative's note at the order's amount; the order's sale weighed
/// against what is held at its amount; delivered at its amount.
#[test]
fn the_cooperative_sells_above_what_it_paid_by_its_margin() {
    use edet_civitas::acts::ActResult;

    let (amount, cost) = (2_200, 2_000);
    let (mut world, anchor, _, c, order) = ordered_at(1, amount, Some(100_000));
    world.economy.purses[anchor].goods = Some(shelves());
    world.close_tick();
    world.open_tick(2, vec![anchor]);
    let p = world.orders[&order].member.expect("paired");
    let sales = &world.persons[anchor].money.town_sales;
    assert!(sales.iter().any(|&(m, a, _)| m == p && a == cost), "its purchase, at its cost: {sales:?}");
    let news = &world.persons[p].news;
    assert!(news.iter().any(|l| l.contains("an order for 20.00")), "the member is told the purchase: {news:?}");
    let note = day_note(&world, anchor);
    assert!(note.contains("You sell at 10% above what you pay your members"), "{note}");
    assert!(note.contains("your purchase of 20.00 of their work"), "the order's line, at its cost: {note}");

    let ask = asked(&member_of(&world, p), "buyer", cost);
    let (a, r) = act(&mut world, 2, anchor, "offer_sale", &ask);
    assert!(!a.is_error, "{}", a.text);
    assert!(matches!(r.as_slice(), [ActResult::Opened { .. }]), "{r:?}");
    let r = sign_first(&mut world, 2, p);
    assert!(matches!(r, ActResult::Applied { .. }), "{r:?}");
    assert_eq!(world.economy.held_for(&order), cost, "held for the order, at what it paid");
    let (_, r) = act(&mut world, 2, anchor, "sign_offer", &serde_json::json!({ "ref": &order[..12] }));
    assert!(matches!(r.as_slice(), [ActResult::Applied { .. }]), "served: {r:?}");
    assert!(world.economy.orders_held.is_empty(), "{:?}", world.economy.orders_held);
    assert_eq!(world.economy.purses[anchor].work_cost, 0, "the work sold whole");
    assert_eq!(world.economy.purses[anchor].goods.map(|g| g.cost), Some(shelves().cost), "its shelves untouched");

    let member = |i: usize| world.persons[i].member.expect("an account");
    let owed = |debtor: usize, creditor: usize| -> u64 {
        let (d, k) = (member(debtor), member(creditor));
        world
            .st()
            .contracts
            .values()
            .filter(|r| r.debtor == d && r.creditor == k)
            .map(|r| r.original)
            .sum()
    };
    assert_eq!(owed(c, anchor), amount, "the customer pays the margin");
    assert_eq!(owed(anchor, p), cost, "the member is paid what the cooperative paid");
}

/// **What a home's note asks of the cooperative carries its margin**
/// (`Economy::open_stock`): on one seed, with and without a margin of 10%,
/// every home draws the same purchases from the cooperative, and with the
/// margin each is 110% of the same purchase without it.
///
/// Mutation that bites: no margin in the cooperative's price.
#[test]
fn what_a_home_asks_of_the_cooperative_carries_its_margin() {
    use edet_civitas::config::ServiceKind;

    let kinds = || {
        vec![ServiceKind {
            name: "repairs".into(),
            share_ppm: 1_000_000,
            min_minor: 1_000,
            max_minor: 3_000,
            goods: false,
            trades: Vec::new(),
        }]
    };
    let town = |margin| {
        let (mut world, _) = stocked_at(false, 1_000_000, kinds(), &|_| false, &|_| false, margin);
        world.open_tick(1, Vec::new());
        world
    };
    let (plain, margined) = (town(None), town(Some(100_000)));
    let anchor = plain.economy.anchor.expect("an anchor");
    assert_eq!(margined.economy.purses[anchor].price_ppm, 1_100_000, "its price");
    let mut drawn = 0;
    for (a, b) in plain.persons.iter().zip(&margined.persons) {
        match (a.money.buy_from, b.money.buy_from) {
            (Some((j, x)), Some((k, y))) if j == anchor => {
                assert_eq!(k, anchor, "the same draw");
                assert_eq!(y, (x as u128 * 1_100_000 / 1_000_000) as u64, "{x} with the margin");
                drawn += 1;
            }
            (x, y) => assert_eq!(x, y, "a draw of anybody else's is the same"),
        }
    }
    assert!(drawn > 0, "homes drew purchases from the cooperative");
}

/// **A member paired with an order is told the cooperative records the
/// sale** (`World::order_buyer`): with nothing else on its note, offering
/// the cooperative the sale itself, it is told today's sale is on the
/// cooperative's note, theirs to record, and nothing is sent; a member not
/// paired, offering the same, is told it sells the cooperative nothing
/// today. Probe 38's paired member, told it sold the cooperative nothing
/// that day, declined the cooperative's request when it came.
///
/// Mutation that bites: leave the pairing out of the check.
#[test]
fn a_member_paired_with_an_order_is_told_the_cooperative_records_the_sale() {
    let amount = 2_000;
    let (mut world, anchor, members, c, digest) = ordered(0, amount);
    world.open_tick(2, std::iter::once(anchor).chain(members.iter().copied()).collect());
    let p = world.orders[&digest].member.expect("paired");
    let other = *members.iter().find(|&&i| i != p && i != c).expect("another member");
    restock_only(&mut world, p);
    restock_only(&mut world, other);
    let ask = asked(&member_of(&world, anchor), "seller", amount);
    let (a, r) = act(&mut world, 2, p, "offer_sale", &ask);
    let carried = format!("today's sale to {} is on their note, theirs to record on edet.", world.name_of(anchor));
    assert!(a.is_error && a.text.contains(&carried), "{}", a.text);
    assert!(r.is_empty(), "nothing sent: {r:?}");
    let (a, _) = act(&mut world, 2, other, "offer_sale", &ask);
    assert!(a.is_error && a.text.contains("you sell them nothing today"), "{}", a.text);
}

/// **A kind's trades are households of the town, and a kind of goods is
/// supplied by homes that work with goods** (`RunConfig::check`).
///
/// Mutations that bite: skip either check.
#[test]
fn a_kinds_trades_are_households_that_can_supply_it() {
    use edet_civitas::config::ServiceKind;

    let of = |name: &str, goods| ServiceKind {
        name: name.into(),
        share_ppm: 500_000,
        min_minor: 1_000,
        max_minor: 3_000,
        goods,
        trades: Vec::new(),
    };
    let kinds = vec![of("groceries", true), of("repairs", false)];
    let (_, cfg) = stocked(false, 1_000_000, kinds, &|n| n.len() % 2 == 0, &|_| false);
    let named = |goods: bool| {
        cfg.households
            .iter()
            .find(|(_, h)| h.goods == goods)
            .map(|(n, _)| n.clone())
            .expect("a household")
    };
    let (goods, plain) = (named(true), named(false));
    let with = |g: &[&String], r: &[&String]| {
        let mut c = cfg.clone();
        c.social.service_kinds[0].trades = g.iter().map(|t| t.to_string()).collect();
        c.social.service_kinds[1].trades = r.iter().map(|t| t.to_string()).collect();
        c.check()
    };
    assert_eq!(with(&[&goods], &[&plain, &goods]), Ok(()));
    let nobody = "nobody's trade".to_string();
    let e = with(&[], &[&nobody]).expect_err("no household");
    assert!(e.contains("\"repairs\" is supplied by \"nobody's trade\", which is no household of the town"), "{e}");
    let e = with(&[&plain], &[]).expect_err("no goods");
    assert!(e.contains(&format!("\"groceries\" is goods, and {plain:?} does not work with goods")), "{e}");
}

/// The share of its opening goods under which a home restocks in the towns
/// of these tests: a quarter.
const RESTOCK_BELOW: u64 = 250_000;

/// A town where every card works with goods and restocks under a quarter of
/// its opening goods (`Stock::restock_below_ppm`), each card from every
/// trade until a test names its own (`World::cfg`'s `restocks_from`, which
/// the morning reads), on its first morning.
fn restocking() -> edet_civitas::world::World {
    use edet_civitas::config::{load_cards, Stock};

    let (mut world, cfg) = supplied_by(0, Vec::new(), |cfg| {
        cfg.economy.stock = Some(Stock {
            goods_ppm: GOODS_PPM,
            priced: false,
            restock_below_ppm: Some(RESTOCK_BELOW),
            anchor_margin_ppm: None,
        });
        cfg.social.anchor_records_purchases = true;
        let cards = load_cards(cfg).expect("the deck loads");
        let names: Vec<String> = cards.iter().map(|c| c.name.clone()).collect();
        for name in &names {
            let h = cfg.households.entry(name.clone()).or_default();
            (h.goods, h.employed) = (true, false);
            cfg.economy.restocks_from.insert(name.clone(), names.clone());
        }
    });
    cfg.check().expect("a town that restocks is a town");
    world.open_tick(1, Vec::new());
    world
}

/// A home's goods, at `held` of an opening of 100.00 of goods.
fn goods_at(held: u64) -> edet_civitas::world::stock::Goods {
    edet_civitas::world::stock::Goods { held, cost: held, opening: 10_000 }
}

/// The homes of `trades` that can restock `home` this morning, in the order
/// a restock takes them: present, with goods, the lowest coin first.
fn restockers(world: &edet_civitas::world::World, home: usize, trades: &[String]) -> Vec<usize> {
    let mut out: Vec<usize> = homes(world, world.tick, false)
        .into_iter()
        .filter(|&i| i != home && world.persons[i].retired.is_none())
        .filter(|&i| trades.contains(&world.persons[i].card_name) && world.economy.purses[i].goods.is_some())
        .collect();
    out.sort_by_key(|&i| (world.economy.purses[i].sells_coin, i));
    out
}

/// **Nothing on `person`'s note today but its restock**: the day's other
/// trades, sales first, would draw on the goods the restock is for.
fn restock_only(world: &mut edet_civitas::world::World, person: usize) {
    let m = &mut world.persons[person].money;
    (m.buy_from, m.sell_to, m.buy_or, m.town_bill_due) = (None, None, None, None);
    m.town_sales.clear();
}

/// The trades a home restocks from in these tests: two trades neither its
/// own nor that of the home of lowest coin of all, so that a restock from
/// any trade would be seen.
fn trades_for(world: &edet_civitas::world::World, home: usize) -> Vec<String> {
    let card = |i: usize| world.persons[i].card_name.clone();
    let all: Vec<String> = homes(world, world.tick, false).into_iter().map(card).collect();
    let any = restockers(world, home, &all)[0];
    let mut trades: Vec<String> = Vec::new();
    for t in all {
        if t != card(home) && t != card(any) && !trades.contains(&t) && trades.len() < 2 {
            trades.push(t);
        }
    }
    trades
}

/// **A home under its restock level restocks from its trades, to its
/// opening** (`world::restock`): on a morning it lives its day with goods
/// under a quarter of its opening, its note carries a restock of exactly
/// what brings them back, from the home of its trades of lowest coin, who is
/// told; its note says it is a restock and that bought it goes into its
/// goods; its day settles it in cash, and its goods are back at the opening.
/// A home with goods above the level, living its day, has none.
///
/// Mutations that bite: restock from any trade; restock short of the
/// opening; restock whatever the level.
#[test]
fn a_home_under_its_restock_level_restocks_from_its_trades_to_its_opening() {
    let mut world = restocking();
    let present = homes(&world, 1, false);
    let (h, above) = (present[0], present[1]);
    let trades = trades_for(&world, h);
    world
        .cfg
        .economy
        .restocks_from
        .insert(world.persons[h].card_name.clone(), trades.clone());
    world.economy.purses[h].goods = Some(goods_at(1_000));
    world.economy.purses[h].cash = 1 << 40;
    world.economy.purses[above].goods = Some(goods_at(3_000));
    world.open_tick(2, vec![h, above]);
    let lines = world.persons[h].money.restocks.clone();
    let [(s, amount)] = lines.as_slice() else { panic!("{lines:?}") };
    let (s, amount) = (*s, *amount);
    assert_eq!(s, restockers(&world, h, &trades)[0], "the trade's home of lowest coin");
    assert_eq!(world.economy.sale_quantity(s, amount), 9_000, "back to the opening");
    assert_eq!(world.persons[above].money.restocks, Vec::new(), "above the level");
    let told = format!(
        "{}, {}, is restocking their goods and buys",
        world.name_of(h),
        edet_civitas::with_article(&world.persons[h].card_name)
    );
    assert!(world.persons[s].news.iter().any(|l| l.starts_with(&told)), "{:?}", world.persons[s].news);
    let note = day_note(&world, h);
    let line = format!(
        "Your restock: your goods are down to 10% of what you opened with, and you need {} of what {}",
        edet_civitas::fmt_minor(amount),
        world.name_of(s)
    );
    assert!(note.contains(&line), "{note}");
    let to = format!(
        ", {}, supplies today to restock them. Bought, it goes into your goods.",
        edet_civitas::with_article(&world.persons[s].card_name)
    );
    assert!(note.contains(&to), "{note}");
    restock_only(&mut world, h);
    let seen = world.seen_of(h);
    world.run_day(2, h, &[], seen);
    assert_eq!(world.economy.purses[h].goods.map(|g| g.held), Some(10_000), "restocked");
}

/// **A restock one supplier cannot fill goes on to the next, and what none
/// fills waits for the home's next day** (`world::restock`): the first home
/// of its trades supplies what its goods allow and the next the rest; with
/// the next holding no goods either, the home's goods, restocked to above
/// the level but short of the opening, are restocked again on its next day.
///
/// Mutations that bite: stop at the first supplier; restock only under the
/// level.
#[test]
fn a_restock_one_supplier_cannot_fill_goes_on_to_the_next() {
    use edet_civitas::world::stock::Goods;

    let mut world = restocking();
    let h = homes(&world, 1, false)[0];
    let trades = trades_for(&world, h);
    world
        .cfg
        .economy
        .restocks_from
        .insert(world.persons[h].card_name.clone(), trades.clone());
    world.economy.purses[h].goods = Some(goods_at(1_000));
    world.economy.purses[h].cash = 1 << 40;
    let order = restockers(&world, h, &trades);
    let first = order[0];
    // Goods covering sales of 3,000 at a third, whatever its coin.
    world.economy.purses[first].goods = Some(Goods { held: 1_000, cost: 1_000, opening: 1_000 });
    world.open_tick(2, vec![h]);
    let order = restockers(&world, h, &trades);
    let lines = world.persons[h].money.restocks.clone();
    assert!(lines.len() >= 2, "{lines:?}");
    assert_eq!(lines[0].0, first);
    assert_eq!(world.economy.sale_quantity(first, lines[0].1), 3_000, "what its goods allow");
    let quantity: u64 = lines.iter().map(|&(s, a)| world.economy.sale_quantity(s, a)).sum();
    assert_eq!(quantity, 9_000);
    assert_eq!(lines[1].0, *order.iter().find(|&&i| i != first).expect("a next"));

    // None of them holds more than the first one's goods: half way back.
    for &i in &order {
        world.economy.purses[i].goods = Some(Goods { held: 0, cost: 0, opening: 1_000 });
    }
    world.economy.purses[first].goods = Some(Goods { held: 1_000, cost: 1_000, opening: 1_000 });
    world.economy.purses[h].goods = Some(goods_at(1_000));
    world.open_tick(3, vec![h]);
    restock_only(&mut world, h);
    let seen = world.seen_of(h);
    world.run_day(3, h, &[], seen);
    let held = world.economy.purses[h].goods.expect("goods").held;
    assert_eq!(held, 4_000, "above the level, short of the opening");
    world.economy.purses[first].goods = Some(Goods { held: 1 << 30, cost: 0, opening: 1 << 30 });
    world.open_tick(4, vec![h]);
    let lines = world.persons[h].money.restocks.clone();
    let quantity: u64 = lines.iter().map(|&(s, a)| world.economy.sale_quantity(s, a)).sum();
    assert_eq!(quantity, 6_000, "the rest, waiting");
}

/// **A restock from the member paired with an order is sized to what the
/// order's sale leaves it, as that sale is delivered** (`world::restock`,
/// `Drawn`): a member whose goods cover three times an order, the only one
/// paired with it, restocks the home that asked with the rest; whichever of
/// the two sales it signs first, it signs the other, and it has no goods left
/// to sell. Probe 40's market stallholder, its goods covering sales of
/// 296.72, sold 72.28 to the cooperative for an order and was refused the
/// restock of 224.44 sized to what was left: it could supply 224.42.
///
/// Mutation that bites: size the restock to the room less the order's
/// quantity.
#[test]
fn a_restock_beside_an_order_is_sized_to_what_the_orders_sale_leaves() {
    use edet_civitas::acts::ActResult;
    use edet_civitas::config::Stock;
    use edet_civitas::world::stock::{Goods, Of, Short};

    for restock_first in [false, true] {
        let case = if restock_first { "restock first" } else { "order first" };
        let amount = 1_000;
        let (mut world, anchor, members, c, digest) = ordered(0, amount);
        let s = *members.iter().find(|&&i| i != c).expect("another member");
        let stock = world
            .cfg
            .economy
            .stock
            .map(|st| Stock { restock_below_ppm: Some(RESTOCK_BELOW), ..st });
        world.cfg.economy.stock = stock;
        let trades = vec![world.persons[s].card_name.clone()];
        world
            .cfg
            .economy
            .restocks_from
            .insert(world.persons[c].card_name.clone(), trades);
        for p in world.economy.purses.iter_mut() {
            p.goods = None;
        }
        world.economy.purses[c].goods = Some(goods_at(1_000));
        world.economy.purses[c].cash = 1 << 40;
        world.economy.purses[s].goods = Some(Goods { held: 1_000, cost: 1_000, opening: 1_000 });
        world.open_tick(2, vec![anchor, c, s]);
        assert_eq!(world.orders[&digest].member, Some(s), "{case}: paired");
        let lines = world.persons[c].money.restocks.clone();
        let [(r, restock)] = lines.as_slice() else { panic!("{case}: {lines:?}") };
        let (r, restock) = (*r, *restock);
        assert_eq!(r, s, "{case}");
        restock_only(&mut world, c);
        restock_only(&mut world, s);
        let sales = [(anchor, amount), (c, restock)];
        let sales = if restock_first { [sales[1], sales[0]] } else { sales };
        for (buyer, a) in sales {
            let ask = asked(&member_of(&world, s), "buyer", a);
            let (t, opened) = act(&mut world, 2, buyer, "offer_sale", &ask);
            assert!(!t.is_error, "{case}: {}", t.text);
            assert!(matches!(opened.as_slice(), [ActResult::Opened { .. }]), "{case}: {opened:?}");
            let signed = sign_first(&mut world, 2, s);
            assert!(matches!(signed, ActResult::Applied { .. }), "{case}: {a}: {signed:?}");
        }
        assert_eq!(world.economy.held_for(&digest), amount, "{case}: held for the order");
        let left = world.economy.supply(s, 1, Some(Of::Goods));
        assert_eq!(left.short, Some(Short::Goods), "{case}: its goods are sold: {left:?}");
    }
}

/// **With restocking on, only a restock goes into a home's goods**
/// (`Economy::deliver`): a goods home's purchase from another on an ordinary
/// draw is used when bought, and its note does not say it goes into its
/// goods; a restock recorded on edet, once its supplier signs, does.
///
/// Mutations that bite: deliver every purchase between goods homes into the
/// buyer's goods; deliver a restock on edet as used.
#[test]
fn with_restocking_only_a_restock_goes_into_a_homes_goods() {
    use edet_civitas::acts::ActResult;

    let mut world = restocking();
    let members = homes(&world, 1, true);
    let (h, s) = (members[0], members[1]);
    world.economy.purses[h].cash = 1 << 40;
    let before = world.economy.purses[h].goods.expect("goods").held;
    draw(&mut world, h, s, false, 2_000);
    assert!(!day_note(&world, h).contains("Bought, it goes into your goods."));
    let seen = world.seen_of(h);
    world.run_day(1, h, &[], seen);
    assert!(world.settled.iter().any(|x| (x.buyer, x.seller, x.paid) == (h, s, true)), "{:?}", world.settled);
    assert_eq!(world.economy.purses[h].goods.map(|g| g.held), Some(before), "used when bought");

    let trades = vec![world.persons[s].card_name.clone()];
    world
        .cfg
        .economy
        .restocks_from
        .insert(world.persons[h].card_name.clone(), trades);
    world.economy.purses[h].goods = Some(goods_at(1_000));
    world.open_tick(2, vec![h]);
    let lines = world.persons[h].money.restocks.clone();
    let Some(&(s, amount)) = lines.first() else { panic!("no restock") };
    restock_only(&mut world, h);
    let ask = asked(&member_of(&world, s), "buyer", amount);
    let (a, r) = act(&mut world, 2, h, "offer_sale", &ask);
    assert!(!a.is_error, "{}", a.text);
    assert!(matches!(r.as_slice(), [ActResult::Opened { .. }]), "{r:?}");
    let r = sign_first(&mut world, 2, s);
    assert!(matches!(r, ActResult::Applied { .. }), "{r:?}");
    let q = world.economy.sale_quantity(s, amount);
    assert_eq!(world.economy.purses[h].goods.map(|g| g.held), Some(1_000 + q), "restocked on edet");
}

/// **A town that restocks names its restocks whole** (`RunConfig::check`):
/// a table without the dial, a dial of nothing or of everything, a card that
/// works with goods and restocks from nothing, a supplier that does not work
/// with goods, and a card the table leaves out are each refused.
///
/// Mutations that bite: skip any of the checks.
#[test]
fn a_town_that_restocks_names_its_restocks_whole() {
    use edet_civitas::config::ServiceKind;

    let kind = ServiceKind {
        name: "repairs".into(),
        share_ppm: 1_000_000,
        min_minor: 1_000,
        max_minor: 3_000,
        goods: false,
        trades: Vec::new(),
    };
    let (_, cfg) = stocked(false, 1_000_000, vec![kind], &|n| n.len() % 2 == 0, &|_| false);
    let named = |goods: bool| {
        cfg.households
            .iter()
            .filter(|(_, h)| h.goods == goods)
            .map(|(n, _)| n.clone())
            .collect::<Vec<_>>()
    };
    let (goods, plain) = (named(true), named(false));
    let whole = |below: Option<u64>| {
        let mut c = cfg.clone();
        c.economy.stock = c
            .economy
            .stock
            .map(|s| edet_civitas::config::Stock { restock_below_ppm: below, ..s });
        for g in &goods {
            c.economy.restocks_from.insert(g.clone(), vec![goods[0].clone()]);
        }
        c
    };
    assert_eq!(whole(Some(RESTOCK_BELOW)).check(), Ok(()));
    let refused = |c: RunConfig, why: &str| {
        let e = c.check().expect_err(why);
        assert!(e.contains(why), "{e}");
    };
    refused(whole(None), "with no economy.stock.restock_below_ppm: nobody restocks");
    refused(whole(Some(0)), "is no share of the opening goods");
    refused(whole(Some(1_000_000)), "is no share of the opening goods");
    let mut c = whole(Some(RESTOCK_BELOW));
    c.economy.restocks_from.insert(goods[1].clone(), Vec::new());
    refused(c, &format!("{:?} restocks from no trade", goods[1]));
    let mut c = whole(Some(RESTOCK_BELOW));
    c.economy.restocks_from.insert(goods[1].clone(), vec![plain[0].clone()]);
    refused(c, &format!("{:?} restocks from {:?}, which does not work with goods", goods[1], plain[0]));
    let mut c = whole(Some(RESTOCK_BELOW));
    c.economy.restocks_from.insert(plain[0].clone(), vec![goods[0].clone()]);
    refused(c, &format!("{:?} is no household that works with goods", plain[0]));
    let mut c = whole(Some(RESTOCK_BELOW));
    c.economy.restocks_from.remove(&goods[1]);
    refused(c, &format!("household {:?} works with goods, and economy.restocks_from names no trade", goods[1]));
}

/// **A person who records on edet the purchases its note brings it**: it
/// reads the requests waiting on it, signs each, trusts whoever sent one up to
/// a thousand, offers every purchase its note carries from somebody with an
/// account, and ends its day. Read off the session it is handed, so its tape
/// is the same tape lived in one sitting or five.
struct Recorder;

impl Model for Recorder {
    fn call(
        &mut self,
        req: &edet_civitas::model::Request,
    ) -> Result<edet_civitas::model::Response, edet_civitas::model::CallError> {
        use serde_json::{json, Value};
        let id = req.messages.len();
        let tool = |name: &str, input: Value| {
            Ok(edet_civitas::model::Response {
                content: vec![json!({ "type": "tool_use", "id": format!("toolu_{id}"), "name": name, "input": input })],
                stop_reason: "tool_use".into(),
                usage: edet_civitas::event::Usage { calls: 1, ..Default::default() },
                reasoning: None,
            })
        };
        if req.tool_choice.as_ref().is_some_and(|c| c["name"] == "write_card") {
            return tool("write_card", json!({ "name": "neighbour", "card": "You mend things.", "tier": "wallet" }));
        }
        let blocks = |m: &Value| m["content"].as_array().cloned().unwrap_or_default();
        let opening = |m: &Value| {
            blocks(m)
                .iter()
                .find_map(|b| b["text"].as_str().filter(|t| t.starts_with("Day ")).map(str::to_string))
        };
        let start = req
            .messages
            .iter()
            .rposition(|m| opening(m).is_some())
            .expect("a session opens on its note");
        let note = opening(&req.messages[start]).expect("the note");
        let session: Vec<Value> = req.messages[start + 1..].iter().flat_map(blocks).collect();
        let called: Vec<&str> = session
            .iter()
            .filter(|b| b["type"] == "tool_use")
            .filter_map(|b| b["name"].as_str())
            .collect();
        let answers: Vec<&str> = session
            .iter()
            .filter(|b| b["type"] == "tool_result")
            .filter_map(|b| b["content"].as_str())
            .collect();
        let n = |name: &str| called.iter().filter(|c| **c == name).count();
        let Some(k) = called.iter().position(|c| *c == "offers") else { return tool("offers", json!({})) };
        let offers: Value = answers.get(k).and_then(|a| serde_json::from_str(a).ok()).unwrap_or(Value::Null);
        let waiting: Vec<Value> = offers["awaiting_me"].as_array().cloned().unwrap_or_default();
        // The cooperative leaves the requests waiting on it to its closing
        // session every fourth day, which then has orders to sell.
        let first = note.lines().next().unwrap_or_default();
        let day: u64 = first
            .trim_start_matches("Day ")
            .split(['.', ','])
            .next()
            .and_then(|d| d.parse().ok())
            .unwrap_or(1);
        let later = note.contains("You hold: goods that cost you") && day.is_multiple_of(4) && !first.contains("later");
        if let Some(e) = waiting.get(n("sign_offer")).filter(|_| !later) {
            return tool("sign_offer", json!({ "ref": e["ref"] }));
        }
        let openers: std::collections::BTreeSet<u64> = waiting
            .iter()
            .filter_map(|e| e["opener"].as_str()?.strip_prefix("member ")?.parse().ok())
            .collect();
        if let Some(m) = openers.iter().nth(n("set_instruction")) {
            return tool("set_instruction", json!({ "kind": "accept_from", "member": m, "max_amount": "1000.00" }));
        }
        let wanted: Vec<(String, String)> = note
            .lines()
            .filter_map(|l| l.strip_prefix("Your trade: you need "))
            .filter_map(|l| {
                let first = l.split(". ").next()?;
                let amount = first.split(' ').next()?.to_string();
                let member = first.rsplit_once("member ")?.1.split(' ').next()?.to_string();
                Some((member, amount))
            })
            .collect();
        if let Some((m, a)) = wanted.get(n("offer_sale")) {
            return tool("offer_sale", json!({ "counterparty": m, "you_are": "buyer", "amount": a, "days": 30 }));
        }
        tool("end_day", json!({}))
    }

    fn name(&self) -> String {
        "recorder".into()
    }
}

/// **The cooperative answers after its members** (`run`, `World::closing_due`):
/// in a town where goods and hours stand behind a sale and every home records
/// the purchases its note brings it, services of goods and of work included,
/// the cooperative is never in the notification round; its closing session,
/// on a day it holds work bought that day or what it holds for an order
/// covers it, is the day's last, after the standing
/// instructions have acted once more on what the round sold it, recorded as
/// any; orders are paired, filled and sold, by the cooperative's signature
/// kept from its own session and given when the instructions act after the
/// member's, and, every fourth day, which it leaves them to, in its closing
/// session; the tape replays; and the index writes the goods, the sales lost
/// and the orders.
///
/// Mutations that bite: leave the cooperative in the round; act the second
/// time without recording it; skip the second time; refuse the
/// cooperative's signature on an order it cannot supply yet.
#[test]
fn the_cooperative_answers_after_its_members() {
    use edet_civitas::config::ServiceKind;
    use edet_civitas::event::Event;

    let kind = |name: &str, goods| ServiceKind {
        name: name.into(),
        share_ppm: 500_000,
        min_minor: 500,
        max_minor: 2_000,
        goods,
        trades: Vec::new(),
    };
    let kinds = vec![kind("groceries", true), kind("repairs", false)];
    let (_, mut cfg) = stocked(false, 600_000, kinds, &|n| n.len() % 2 == 0, &|_| false);
    // One day after another, each lived by this model (`Runner::live`).
    (cfg.turn_budget, cfg.target_ticks, cfg.concurrency) = (300, 20, 0);
    let dir = std::env::temp_dir().join(format!("edet-civitas-stocked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut model = Recorder;
    let mut runner = Runner::start(cfg, &dir, model.name()).expect("a run starts");
    let opts = Options { api_key_file: None, days: None };
    runner.live(&mut model, &opts, &mut |_| {}).expect("the run lives to its end");
    edet_civitas::index::build(&dir).expect("the index builds");
    let days = std::fs::read_to_string(dir.join("player").join("days.jsonl")).expect("the index's days");
    let mut keys = std::collections::BTreeSet::new();
    for line in days.lines() {
        keys_in(&serde_json::from_str(line).expect("a day"), &mut keys);
    }
    for key in ["goods", "sold_today", "full_day", "work_today", "price_ppm", "own_hours", "lost", "orders"] {
        assert!(keys.contains(key), "the index does not write {key}");
    }
    let (_, r) = replay(&dir, None).expect("the tape replays");
    let anchor = r.world.economy.anchor.expect("an anchor");
    let (mut closing, mut second, mut sold, mut given) = (0, 0, 0, 0);
    let mut schedule = Vec::new();
    let mut day: Vec<&Event> = Vec::new();
    for e in &r.events {
        match e {
            Event::TickOpened { schedule: s, .. } => {
                schedule = s.clone();
                day.clear();
            }
            Event::TickClosed { .. } => {
                let sessions: Vec<usize> = day
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| matches!(e, Event::Day { .. } | Event::Silent { .. }))
                    .map(|(k, _)| k)
                    .collect();
                let mine: Vec<usize> = sessions
                    .iter()
                    .copied()
                    .filter(|&k| matches!(day[k], Event::Day { person, .. } | Event::Silent { person, .. } if *person == anchor))
                    .collect();
                let own = usize::from(schedule.contains(&anchor));
                assert!(mine.len() <= own + 1, "{mine:?}");
                if mine.len() > own {
                    closing += 1;
                    let at = *mine.last().expect("its session");
                    assert_eq!(Some(&at), sessions.last(), "the cooperative's session is not the day's last");
                    if let Event::Day { results, .. } = day[at] {
                        sold += results
                            .iter()
                            .filter(|r| matches!(r, edet_civitas::acts::ActResult::Applied { .. }))
                            .count();
                    }
                }
                let passes: Vec<usize> = (0..day.len())
                    .filter(|&k| matches!(day[k], Event::Instructions { .. }))
                    .collect();
                if passes.len() > 1 {
                    second += 1;
                    assert!(sessions.iter().any(|&k| k < passes[1]), "a second pass before any session");
                }
                // The cooperative's signatures its own session kept today,
                // and those of them the instructions gave.
                let kept: std::collections::BTreeSet<&String> = day
                    .iter()
                    .filter_map(|e| match e {
                        Event::Day { person, results, .. } if *person == anchor => Some(results),
                        _ => None,
                    })
                    .flatten()
                    .filter_map(|r| match r {
                        edet_civitas::acts::ActResult::Kept { digest } => Some(digest),
                        _ => None,
                    })
                    .collect();
                for &k in &passes {
                    if let Event::Instructions { fired, results, .. } = day[k] {
                        given += fired
                            .iter()
                            .zip(results)
                            .filter(|((i, a), r)| {
                                *i == anchor
                                    && matches!(a, edet_civitas::acts::Act::Sign { digest } if kept.contains(digest))
                                    && matches!(r, edet_civitas::acts::ActResult::Applied { .. })
                            })
                            .count();
                    }
                }
            }
            e => day.push(e),
        }
    }
    assert!(closing > 0, "{closing} closing sessions");
    assert!(second > 0, "the instructions never acted a second time");
    assert!(sold > 0, "the cooperative sold nothing in its closing sessions");
    assert!(given > 10, "{given} of the cooperative's kept signatures given");
    std::fs::remove_dir_all(&dir).ok();
}

/// **A repayment in kind takes what a sale takes** (`Day::repay`,
/// `World::complete`): a goods home that owes is refused a repayment its goods
/// cannot supply, with what it can; supplied, the repayment is a sale, and its
/// goods and day give what any sale of it gives.
///
/// Mutation that bites: let a repayment past the supply.
#[test]
fn a_repayment_in_kind_takes_what_a_sale_takes() {
    use edet_civitas::acts::ActResult;
    use edet_civitas::world::stock::Goods;
    use serde_json::json;

    let (mut world, _) = stocked(false, 0, Vec::new(), &|_| true, &|_| false);
    let seed = world
        .persons
        .iter()
        .position(|p| p.founder && !p.anchor && !p.supplier)
        .expect("a seed member");
    let home = world
        .persons
        .iter()
        .position(|p| p.member.is_some() && !p.founder && !p.anchor && !p.supplier)
        .expect("a member");
    world.open_tick(1, Vec::new());
    world.economy.purses[seed].goods = Some(plenty());
    let amount = world.economy.worth(seed, world.economy.full_day(seed)) / 4;
    let ask = asked(&member_of(&world, home), "seller", amount);
    let r = trade(&mut world, 1, seed, home, ask);
    assert!(matches!(r.as_slice(), [ActResult::Applied { contract: Some(_), .. }]), "{r:?}");
    world.open_tick(2, Vec::new());
    let h = world.persons[home].member.expect("an account");
    let contract = world
        .st()
        .contracts
        .values()
        .find(|c| c.debtor == h)
        .map(|c| c.id)
        .expect("the IOU");
    let part = world.economy.worth(home, world.economy.full_day(home)) / 8;
    world.economy.purses[home].goods = Some(Goods { held: 0, cost: 0, opening: 1 });
    draw(&mut world, home, seed, true, part);
    let repay = json!({ "contract": contract, "amount": edet_civitas::fmt_minor(part) });
    let a = answer(&world, 2, home, "repay", &repay);
    assert!(a.is_error && a.text.starts_with("You can supply none of it today"), "{}", a.text);

    world.economy.purses[home].goods = Some(plenty());
    let (a, r) = act(&mut world, 2, home, "repay", &repay);
    assert!(!a.is_error, "{}", a.text);
    assert!(matches!(r.as_slice(), [ActResult::Opened { .. }]), "{r:?}");
    let r = sign_first(&mut world, 2, seed);
    assert!(matches!(r, ActResult::Applied { .. }), "{r:?}");
    let q = world.economy.sale_quantity(home, part);
    assert_eq!(world.economy.purses[home].goods.expect("goods").held, plenty().held - goods_of(q));
    assert_eq!(world.economy.purses[home].sold_today, q);
}

/// **Goods are accounted for** (`Economy::deliver`): over ninety days of a
/// town where some homes trade with goods, some are employed and prices move,
/// every goods home holds each night what it opened the day with, plus what
/// it bought that day of goods homes, less the goods share of what it sold,
/// read off the day's settlements and the sales it could not supply whole;
/// and never less than nothing.
///
/// Mutations that bite: take the quantity and not its goods share; put a
/// purchase in twice.
#[test]
fn goods_are_accounted_for() {
    let (mut world, cfg) = stocked(true, 300_000, Vec::new(), &|n| n.len() % 2 == 0, &|n| n.len() % 3 == 0);
    let anchor = world.economy.anchor.expect("an anchor");
    let supplier = edet_civitas::world::supplier_index(&cfg);
    let n = world.persons.len();
    let (mut sold, mut bought) = (0u64, 0u64);
    for t in 1..=90 {
        let living: Vec<usize> = (0..n).filter(|&i| world.persons[i].joined_tick <= t).collect();
        world.open_tick(t, living.clone());
        let mut expect: Vec<Option<i128>> =
            world.economy.purses.iter().map(|p| p.goods.map(|g| g.held as i128)).collect();
        for &p in &living {
            let seen = world.seen_of(p);
            world.run_day(t, p, &[], seen);
        }
        let mut lost = world.lost.clone();
        let goods_home = |i: usize, e: &[Option<i128>]| i != anchor && i != supplier && e[i].is_some();
        for s in &world.settled {
            if !(s.paid || s.owed > 0) {
                continue;
            }
            let key = (s.person, s.buyer, s.seller, s.amount);
            let supplied = match lost.iter().position(|l| (l.person, l.buyer, l.seller, l.asked) == key) {
                Some(k) => lost.remove(k).supplied,
                None => s.amount,
            };
            if supplied == 0 || !goods_home(s.seller, &expect) {
                continue;
            }
            let q = world.economy.sale_quantity(s.seller, supplied);
            *expect[s.seller].as_mut().expect("goods") -= goods_of(q) as i128;
            sold += 1;
            if goods_home(s.buyer, &expect) {
                *expect[s.buyer].as_mut().expect("goods") += q as i128;
                bought += 1;
            }
        }
        for i in (0..n).filter(|&i| i != anchor) {
            let held = world.economy.purses[i].goods.map(|g| g.held as i128);
            assert_eq!(held, expect[i], "day {t}, household {i}");
            assert!(held.is_none_or(|h| h >= 0));
        }
    }
    assert!(sold > 100 && bought > 30, "{sold} sales of goods, {bought} into goods");
}
