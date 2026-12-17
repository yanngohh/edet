//! Tests of the player's index.

use crate::acts::Act;
use crate::world::World;

use super::doors::{door_of, DoorBook, Which};

use super::*;

use crate::acts::{ActResult, Ask, Side};

fn world() -> World {
    let mut cfg = crate::config::RunConfig::default();
    cfg.model.backend = crate::config::Backend::Scripted;
    cfg.repo = concat!(env!("CARGO_MANIFEST_DIR"), "/../..").into();
    let cards = crate::config::load_cards(&cfg).expect("the deck loads");
    World::found(&cfg, &crate::world::genesis(&cfg, &cards)).expect("the town is founded")
}

fn offer(ask: Ask) -> Act {
    Act::Offer { ask, required: Vec::new(), nonce: String::new(), not_after_epoch: 0, newcomer: None }
}

/// **An offer through a door is counted against that door from its
/// opening to what became of it**: the seller door by whether the buyer's
/// own balance and cover pay all of it, the buyer door apart, and each
/// answer — a signature that seats, a refusal, the newcomer's decline,
/// the opener's withdrawal — once, on the offer it answers.
#[test]
fn an_offer_through_a_door_is_counted_against_that_door_to_its_end() {
    let mut w = world();
    let outsider = w
        .persons
        .iter()
        .find(|p| p.member.is_none())
        .expect("somebody has no account")
        .index;
    let (opener, buyer) = w.persons.iter().find_map(|p| p.member.map(|m| (p.index, m))).expect("a member");
    let sell = |seller, buyer, amount_minor| Ask::Sell { seller, buyer, amount_minor, term: 30 };
    let from_town = |amount| sell(Side::Person(outsider), Side::Member(buyer), amount);

    // A buyer with a balance to pay all of it, and the same buyer past it.
    w.d.0.st.members.get_mut(&buyer).expect("the buyer's row").pos = 5_000;
    let past_it = 5_000 + 1_000_000_000;
    assert!(matches!(door_of(&w, &from_town(5_000)), Some(Which::SellerFunded)));
    assert!(matches!(door_of(&w, &from_town(past_it)), Some(Which::SellerIou)));
    assert!(matches!(door_of(&w, &sell(Side::Member(buyer), Side::Person(outsider), 100)), Some(Which::Buyer)));
    assert!(door_of(&w, &sell(Side::Member(buyer), Side::Member(buyer + 1), 100)).is_none());

    let mut doors = Doors::default();
    let mut book = DoorBook::default();
    let opened = |d: &str| ActResult::Opened { digest: d.into() };
    let sign = |d: &str| Act::Sign { digest: d.into() };
    let decline = |d: &str| Act::Decline { digest: d.into() };
    book.act(&w, opener, &offer(from_town(5_000)), &opened("a"), &mut doors);
    book.act(&w, opener, &offer(from_town(5_000)), &opened("b"), &mut doors);
    book.act(&w, opener, &offer(from_town(past_it)), &opened("c"), &mut doors);
    book.act(&w, opener, &offer(from_town(past_it)), &opened("d"), &mut doors);
    book.act(&w, opener, &offer(sell(Side::Member(buyer), Side::Person(outsider), 100)), &opened("e"), &mut doors);
    let applied = |seated: Vec<u64>| ActResult::Applied { tx_id: String::new(), contract: None, seated };
    book.act(&w, outsider, &sign("a"), &applied(vec![99]), &mut doors);
    // An answer is counted once: the second signature names no open offer.
    book.act(&w, outsider, &sign("a"), &applied(vec![99]), &mut doors);
    book.act(&w, outsider, &decline("b"), &ActResult::Declined { digest: "b".into() }, &mut doors);
    book.act(&w, outsider, &sign("c"), &ActResult::Refused { code: "ET-BND-006".into() }, &mut doors);
    book.act(&w, opener, &decline("d"), &ActResult::Declined { digest: "d".into() }, &mut doors);

    let f = &doors.seller_funded;
    assert_eq!((f.offers, f.signed, f.seated, f.declined, f.refused, f.withdrawn), (2, 1, 1, 1, 0, 0), "{f:?}");
    let i = &doors.seller_iou;
    assert_eq!((i.offers, i.signed, i.declined, i.refused, i.withdrawn), (2, 0, 0, 1, 1), "{i:?}");
    let b = &doors.buyer;
    assert_eq!((b.offers, b.signed, b.declined), (1, 0, 0), "{b:?}");
    assert!(
        doors.line().contains(
            "buyer door: 1 offered, 0 signed (0 seated), 0 declined, 0 refused, 0 withdrawn, 1 open or lapsed"
        ),
        "{}",
        doors.line()
    );
}

/// **An adoption line is a member's own day's** (`World::own_day`): a
/// notified session's note carries none of the day's trades, so a line it
/// never showed is counted neither unanswered nor anything else, and nor is
/// one off a session after a silent own day.
///
/// Mutations that bite: count the line on any first session of the tick
/// (`w.schedule.contains` dropped from `TickLines::day`); `TickLines::silent`
/// marking nothing.
#[test]
fn an_adoption_line_is_counted_on_a_member_s_own_day_only() {
    let mut w = world();
    let outsider = w
        .persons
        .iter()
        .find(|p| p.member.is_none())
        .expect("somebody has no account")
        .index;
    let member = w.persons.iter().find(|p| p.member.is_some()).expect("a member").index;
    let mut lines = TickLines::default();
    let mut a = Adoption::default();
    let mut tick = |w: &mut World, t: u64, schedule: Vec<usize>, silent: bool, a: &mut Adoption| {
        w.open_tick(t, schedule);
        let m = &mut w.persons[member].money;
        m.buy_from = Some((outsider, 1_000));
        m.sell_to = None;
        m.town_sales.clear();
        lines.open(w);
        if silent {
            lines.silent(member);
        }
        lines.day(w, member, &[], &[], a);
        lines.close(a);
    };
    tick(&mut w, 1, Vec::new(), false, &mut a);
    assert_eq!(a.outsider_lines, 0, "a notified session's line: {a:?}");
    tick(&mut w, 2, vec![member], false, &mut a);
    assert_eq!((a.outsider_lines, a.unanswered), (1, 1), "the member's own day's line: {a:?}");
    tick(&mut w, 3, vec![member], true, &mut a);
    assert_eq!(a.outsider_lines, 1, "a session after a silent own day: {a:?}");
}

/// **A day's snapshot records every bill owed to the administration**
/// (`world::Billed`, `EconomyConfig::bills_to_anchor_ppm`), so a reader can
/// tell, term by term, how many and how much went on edet and how, and how
/// much was paid in cash or left owed: a bill recorded on edet, beside the
/// sale that booked it and its four parts (`Sale::bill`); a bill paid at once
/// on a day its home did not live, short of its cash; and every household's
/// unpaid bills with the administration's part of them.
///
/// Mutations that bite: leave `bills` out of the snapshot; write a purse's
/// `arrears` as what it owes outside the town alone.
#[test]
fn a_day_s_snapshot_records_every_bill_owed_to_the_administration() {
    use crate::tools::Day;
    use serde_json::json;

    let mut cfg = crate::config::RunConfig::default();
    cfg.model.backend = crate::config::Backend::Scripted;
    cfg.repo = concat!(env!("CARGO_MANIFEST_DIR"), "/../..").into();
    cfg.economy.bills_to_anchor_ppm = 400_000;
    let cards = crate::config::load_cards(&cfg).expect("the deck loads");
    let mut w = World::found(&cfg, &crate::world::genesis(&cfg, &cards)).expect("the town is founded");
    let anchor = w.persons.iter().position(|p| p.anchor).expect("an anchor");
    let home = w.persons.iter().position(|p| !p.anchor && p.member.is_some()).expect("a home");
    let mut scout = w.clone();
    let due = (1..=30u64)
        .find(|&t| {
            scout.open_tick(t, vec![home]);
            scout.persons[home].money.town_bill_due.is_some()
        })
        .expect("a bill within a month");
    // Another home whose bill falls due the same day, not living it.
    let away = (0..w.persons.len())
        .find(|&i| i != anchor && i != home && scout.bills.iter().any(|b| b.person == i))
        .expect("another home billed that day");
    for t in 1..due {
        w.open_tick(t, Vec::new());
    }
    w.economy.purses[away].cash = 0;
    w.open_tick(due, vec![home]);
    let m = &mut w.persons[home].money;
    (m.buy_from, m.sell_to) = (None, None);
    m.town_sales.clear();
    let (_, amount) = w.persons[home].money.town_bill_due.expect("the bill is on the note");
    let errors = std::collections::BTreeMap::new();
    let mut day = Day::new(&w, &errors, home, due);
    let member = w.persons[anchor].member.expect("an account").to_string();
    let input = json!({ "counterparty": member, "you_are": "buyer", "amount": crate::fmt_minor(amount), "days": 30 });
    let a = day.call("offer_sale", &input);
    assert!(!a.is_error, "{}", a.text);
    let acts = day.acts.clone();
    let seen = w.seen_of(home);
    let digest = match w.run_day(due, home, &acts, seen).as_slice() {
        [ActResult::Opened { digest }] => digest.clone(),
        other => panic!("{other:?}"),
    };
    let seen = w.seen_of(anchor);
    let signed = w.run_day(due, anchor, &[Act::Sign { digest }], seen);
    assert!(matches!(signed.as_slice(), [ActResult::Applied { .. }]), "{signed:?}");

    let snap = snapshot(&w, due, &[], &[], &[]);
    let bills = snap["bills"].as_array().expect("the day's bills");
    let of = |i: usize| {
        bills
            .iter()
            .find(|b| b["person"] == json!(i))
            .unwrap_or_else(|| panic!("{bills:?}"))
    };
    let (on_edet, at_once) = (of(home), of(away));
    assert_eq!((on_edet["recorded"].clone(), on_edet["on_note"].clone()), (json!(true), json!(true)), "{on_edet}");
    assert_eq!(on_edet["amount"], json!(amount));
    assert_eq!((at_once["on_note"].clone(), at_once["cash"].clone()), (json!(false), json!(0)), "{at_once}");
    assert_eq!(at_once["arrears"], at_once["amount"], "{at_once}");
    let sales = snap["sales"].as_array().expect("the day's sales");
    let booked = sales
        .iter()
        .find(|s| s["bill"] == json!(due))
        .unwrap_or_else(|| panic!("{sales:?}"));
    assert_eq!((booked["buyer"].clone(), booked["amount"].clone()), (json!(home), json!(amount)), "{booked}");
    let parts: u64 = ["netted", "balance", "covered", "iou"]
        .iter()
        .map(|k| booked[k].as_u64().unwrap_or(0))
        .sum();
    assert_eq!(parts, amount, "how it was paid: {booked}");
    let purse = snap["purses"]
        .as_array()
        .and_then(|p| p.iter().find(|p| p["person"] == json!(away)).cloned())
        .expect("the purse");
    let p = &w.economy.purses[away];
    assert_eq!(purse["arrears_to_anchor"], json!(p.arrears_to_anchor));
    assert_eq!(purse["arrears"], json!(p.arrears + p.arrears_to_anchor), "every unpaid bill: {purse}");
    assert!(p.arrears_to_anchor > 0);
}
