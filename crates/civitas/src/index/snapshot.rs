//! The views the player reads: one snapshot of the world per day, and the views of acts, events and the run
//! inside it.

use serde_json::{json, Value};

use edet_state::state::State;
use edet_state::types::ContractStatus;

use crate::acts::Act;
use crate::event::Event;
use crate::tape;
use crate::world::{describe_act, World};

use super::doors::Adoption;

/// The rows a day's sweep marked expired, read at the opening against the
/// previous close. A snapshot is the day at its CLOSE, and a default the
/// sweep marks in the morning and a cure pays off by evening never appears in
/// one: pilot-6's seed members took over seventeen covered defaults that way,
/// every one invisible to a reader of the closes, while the player's
/// milestone said the first default came on day 68.
pub(super) fn expired_ids(w: &World) -> std::collections::BTreeSet<u64> {
    w.st()
        .contracts
        .values()
        .filter(|c| c.status == ContractStatus::Expired)
        .map(|c| c.id)
        .collect()
}

pub(super) fn snapshot(w: &World, tick: u64, events: &[Value], expired_today: &[u64], draws: &[Value]) -> Value {
    let st = w.st();
    // What the levy has lent on a member's legs (a seed member's, or an
    // inviter's) and the member still owes back, summed over its live legs
    // (`Contract.lent`): its own side of what the holders' `levied` tallies
    // are owed.
    let mut owed_back: std::collections::BTreeMap<u64, u64> = std::collections::BTreeMap::new();
    for c in st.contracts.values() {
        let live = matches!(c.status, ContractStatus::Active | ContractStatus::Expired);
        if live && c.lent > 0 {
            *owed_back.entry(c.debtor).or_default() += c.lent;
        }
    }
    let members: Vec<Value> = st
        .members
        .values()
        .map(|m| {
            json!({
                "id": m.id,
                "person": w.person_of_member(m.id),
                "status": edet_view::disclose::status_str(m.status),
                "capacity": State::to_minor(st.capacity_of(m.id)),
                // What the member OWES, gross: the medium's other face is
                // `negative_debt`, what the community owes the member.
                "debt": m.debt_out,
                "negative_debt": m.pos,
                // What the levy took from this member's negative debt and has
                // not yet handed back.
                "levied": m.levied,
                "owed_back": owed_back.get(&m.id).copied().unwrap_or(0),
                "seed": st.seed_members.get(&m.id).copied().unwrap_or(0),
                "open_default": m.rep.open_default,
            })
        })
        .collect();
    let edges: Vec<Value> = st.edges.iter().map(|((c, d), w)| json!([c, d, w])).collect();
    let contracts: Vec<Value> = st
        .contracts
        .values()
        .map(|c| {
            json!({
                "id": c.id,
                "debtor": c.debtor,
                "creditor": c.creditor,
                "original": c.original,
                "outstanding": c.outstanding,
                "maturity_epoch": c.maturity_epoch,
                // A piece of a purchase, subrogated at its default
                // (`loss::subrogated_claim`) or carried (`sale::carry`), keeps
                // the purchase's debtor and both these epochs: a row first
                // seen after the epoch it was accepted in is old credit in a
                // new row, and the rows sharing the three are one purchase
                // (`scripts/persona-figures.py`, `Tape.purchase_of`).
                "created_epoch": c.created_epoch,
                "accepted_epoch": c.accepted_epoch,
                "status": edet_view::disclose::contract_status_str(c.status),
                "covered": c.covered,
                "uncovered": c.uncovered,
                // Whom the row is owed to; a leg (a seed member's or an
                // inviter's share of a default) is owed to the community, and
                // once the levy has lent all of it, back to the holders
                // (`levy`). `lent` is the part lent so far.
                "owed": edet_view::disclose::owed_str(c.owed),
                "lent": c.lent,
                // Who stands behind the row, if anybody: the inviter (its
                // creditor), or the member a seller-door newcomer was seated
                // by, on the newcomer's first purchase (`Seat.stood`).
                "guarantor": c.guarantor,
            })
        })
        .collect();
    let purses: Vec<Value> = w
        .economy
        .purses
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut v = json!({
                "person": i,
                "cash": p.cash,
                // Every bill the household owes, and of it what it owes the
                // town's administration (`Purse::arrears_to_anchor`).
                "arrears": p.unpaid_bills(),
                "arrears_to_anchor": p.arrears_to_anchor,
                // What it owes other households for trades its cash could
                // not pay (`Purse::owed`).
                "owed_for_trades": p.owed_for_trades(),
                "income_cut": p.cut_until.is_some(),
            });
            // Where the town has goods and hours (`EconomyConfig::stock`):
            // the goods it held at the close, as a quantity at base prices
            // with what they cost it and what it opened with (none for a home
            // that sells its hours alone); what of its day it sold, as a
            // quantity, of a full day; the work the cooperative bought and did
            // not sell; its price, in parts per million of the town's; and
            // whether its hours were its own.
            if w.economy.stocked() {
                v["goods"] = json!(p.goods);
                v["sold_today"] = json!(p.sold_today);
                v["full_day"] = json!(w.economy.full_day(i));
                v["work_today"] = json!(p.work_today);
                v["price_ppm"] = json!(p.price_ppm);
                v["own_hours"] = json!(w.economy.own_hours(i));
            }
            v
        })
        .collect();
    let mut day = json!({
        "tick": tick,
        "epoch": st.epoch,
        "members": members,
        "edges": edges,
        "contracts": contracts,
        "purses": purses,
        "economy": { "index_ppm": w.economy.index_ppm, "regime": w.economy.regime, "published": w.economy.indicator() },
        "seed": st.seed_members.values().sum::<u64>(),
        // The reserve (`State::recovered`): negative debt nobody holds, handed
        // back to the holders the levy took from and lending legs before them.
        "reserve": st.recovered,
        "seat_committed": edet_kernel::flow::committed_total(&st.seat_committed),
        "pending_offers": w.pool.live_count(st.epoch),
        "expired_today": expired_today,
        "draws": draws,
        "square": w.square.iter().filter(|s| s.tick == tick).collect::<Vec<_>>(),
        // The day's trades the town paid in cash because nobody recorded them
        // on edet, or because every offer of one was declined before the day
        // closed (`declined`), paid or not for want of the buyer's cash.
        "settled": w.settled,
        // Every trade a person's own day's note carried (`World::own_day`;
        // a notified session's note carries none): on edet or in cash, and
        // whether the buyer's cash fell short of it (`world::Traded`). A
        // home's bill from the administration is among `bills`, not here.
        "trades": w.traded,
        // Every sale the day applied and the four parts it was paid in, read
        // at its own transition (`world::Sale`): a row's first sight here is
        // the close, after whatever paid on it since its booking. A sale that
        // books a home's bill from the administration names that bill's day
        // (`bill`).
        "sales": w.sales,
        // Every bill the day owed to the town's administration
        // (`world::Billed`): on a lived day's note, recorded on edet or paid
        // in cash at its end, or paid at once on a day its home did not live,
        // and what cash paid of it and left owed; and every bill recorded on
        // an earlier day whose offer left the pool unbooked today, paid in
        // cash today (`unbooked`, its own `day`).
        "bills": w.bills,
        "mail": w.mail.iter().filter(|m| m.tick == tick).collect::<Vec<_>>(),
        "events": events,
    });
    // Every sale the day's cash settled for less than was asked, its seller
    // short of goods or hours (`world::Lost`), where the town has them.
    // And the homes' requests waiting on the cooperative at the close, by
    // digest, each with the member it was paired with that morning
    // (`World::orders`).
    if w.economy.stocked() {
        day["lost"] = json!(w.lost);
        day["orders"] = json!(w.orders);
    }
    day
}

fn act_view(a: &Act) -> Value {
    let mut v = serde_json::to_value(a).unwrap_or(Value::Null);
    v["describe"] = json!(describe_act(a));
    v["parties"] = json!(parties_of(a));
    v
}

/// **Who an act names, as the ledger names them.** An outcome says a
/// reference and never a person — "offer sent, waiting for the others" is true
/// of every offer ever sent — so the row carries the people its act is about,
/// and what to call them is the reader's business, not the ledger's.
fn parties_of(a: &Act) -> Vec<Value> {
    use crate::acts::{Ask, Side};
    let side = |s: &Side| match s {
        Side::Member(id) => json!({ "member": id }),
        // `n` is which of this owner's newcomers it is, so a reader can find
        // the person the key became.
        Side::Newcomer { owner, n } => json!({ "newcomer": true, "owner": owner, "n": n }),
        // A person of the town named by address, seated by this trade.
        Side::Person(i) => json!({ "person": i }),
    };
    let of_ask = |ask: &Ask| match ask {
        Ask::Lend { creditor, debtor, .. } => vec![side(creditor), side(debtor)],
        Ask::Sell { seller, buyer, .. } => vec![side(seller), side(buyer)],
        _ => Vec::new(),
    };
    match a {
        Act::Offer { ask, .. } | Act::Solo { ask } => of_ask(ask),
        Act::PayCash { to, .. } | Act::Message { to, .. } => vec![json!({ "person": to })],
        _ => Vec::new(),
    }
}

/// How one event appears in a day's list, or `None` for the events that are
/// the day's own frame.
pub(super) fn event_view(e: &Event) -> Option<Value> {
    let with = |a: &Act, r: &crate::acts::ActResult| json!({ "act": act_view(a), "result": r, "says": r.describe() });
    Some(match e {
        Event::TickOpened { schedule, .. } => json!({ "event": "opened", "schedule": schedule }),
        Event::CardWritten { person, name, card, tier, .. } => {
            json!({ "event": "card", "person": person, "name": name, "card": card, "tier": tier })
        }
        Event::Day { person, acts, results, refused, usage, exchange, .. } => json!({
            "event": "day",
            "person": person,
            "exchange": exchange,
            "acts": acts.iter().zip(results).map(|(a, r)| with(a, r)).collect::<Vec<_>>(),
            "refused": refused.iter().map(|(a, r)| with(a, r)).collect::<Vec<_>>(),
            "usage": usage,
        }),
        Event::Silent { person, reason, .. } => json!({ "event": "silent", "person": person, "reason": reason }),
        Event::Instructions { fired, results, .. } => json!({
            "event": "instructions",
            "fired": fired.iter().zip(results).map(|((p, a), r)| {
                let mut v = with(a, r);
                v["person"] = json!(p);
                v
            }).collect::<Vec<_>>(),
        }),
        Event::Violation { person, act, tx, signers, invariant, .. } => json!({
            "event": "violation", "person": person, "act": act, "tx": tx, "signers": signers, "invariant": invariant,
        }),
        Event::ModelChanged { from, to, .. } => json!({ "event": "model_changed", "from": from, "to": to }),
        Event::Ended { reason, .. } => json!({ "event": "ended", "reason": reason }),
        Event::Reopened { cap_dollars, spent, .. } => {
            json!({ "event": "reopened", "cap_dollars": cap_dollars, "spent": spent })
        }
        Event::TickClosed { .. } | Event::Genesis { .. } => return None,
    })
}

pub(super) fn run_view(manifest: &tape::Manifest, w: &World, ticks: &[Value], adoption: &Adoption) -> Value {
    let persons: Vec<Value> = w
        .persons
        .iter()
        .map(|p| {
            let mut v = serde_json::to_value(w.record_of(p)).unwrap_or(Value::Null);
            v["retired"] = json!(p.retired);
            v
        })
        .collect();
    json!({
        "not_a_run": manifest.not_a_run,
        "backend": manifest.backend,
        "model": manifest.model,
        "world_seed": manifest.config.world_seed,
        "control": manifest.config.control,
        "turn_budget": manifest.config.turn_budget,
        "turns_used": w.turns_used,
        "ended": w.ended,
        "genesis_epoch": w.genesis_epoch,
        "persons": persons,
        "ticks": ticks,
        "adoption": adoption,
    })
}

pub(super) fn life_entry(x: &tape::Exchange) -> Value {
    json!({ "tick": x.tick, "what": x.what, "exchange": x.id, "messages": x.messages })
}
