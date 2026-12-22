//! **What the player reads: a tape replayed into one snapshot per day.**
//!
//! The player never replays the ledger; it scrubs through these. Each day's
//! snapshot is the ledger as it stood when the day closed — every member with
//! their capacity, debt, seed and default, every stake, every contract —
//! beside every household's money and the published figures, and the day's
//! events with what each came to. It is the whole view, not a member's: the
//! player is for watching the community, not for being in it.
//!
//! Replaying to build it also checks the tape, because every event must come
//! to what the tape says it came to.
//!
//! ```text
//! <run>/player/run.json       the run: manifest essentials, everybody, the days
//! <run>/player/days.jsonl     one snapshot per closed day
//! <run>/player/lives/<i>.json person i's whole conversation, day by day
//! ```

use std::io::Write;
use std::path::Path;

use serde_json::{json, Value};

use crate::acts::Act;
use crate::event::Event;
use crate::run::replay_each;
use crate::tape;
use crate::world::World;

mod doors;
mod snapshot;
#[cfg(test)]
mod tests;
mod ticks;

pub use doors::{Adoption, Door, Doors};

use doors::{draws_at, DoorBook};
use snapshot::{event_view, expired_ids, life_entry, run_view, snapshot};
use ticks::TickLines;

pub fn build(dir: &Path) -> Result<String, String> {
    let out_dir = dir.join("player");
    std::fs::create_dir_all(out_dir.join("lives")).map_err(|e| e.to_string())?;
    let days_path = out_dir.join("days.jsonl");
    let mut days = std::io::BufWriter::new(std::fs::File::create(&days_path).map_err(|e| e.to_string())?);
    let mut today: Vec<Value> = Vec::new();
    let mut ticks: Vec<Value> = Vec::new();
    let mut failure: Option<String> = None;
    // The last closed day is held back until another day closes, so events
    // that arrive after it without opening a new day — a run ending on its
    // budget — join that day rather than becoming a second frame of it.
    let mut held: Option<Value> = None;
    let mut opened_since = false;
    // What the sweep expired since the last close, read at each opening.
    let mut expired_at_close = std::collections::BTreeSet::new();
    let mut expired_today: Vec<u64> = Vec::new();
    // What the opening dealt, and what members did with the lines that named
    // somebody with no account.
    let mut draws_today: Vec<Value> = Vec::new();
    let mut adoption = Adoption::default();
    let mut lines = TickLines::default();
    let mut book = DoorBook::default();
    let write = |days: &mut std::io::BufWriter<std::fs::File>, snap: &Value| {
        serde_json::to_writer(&mut *days, snap)
            .map_err(|e| e.to_string())
            .and_then(|_| days.write_all(b"\n").map_err(|e| e.to_string()))
    };
    let mut each = |w: &World, e: &Event| {
        match e {
            Event::Day { person, acts, results, .. } => {
                lines.day(w, *person, acts, results, &mut adoption);
                for (act, r) in acts.iter().zip(results) {
                    book.act(w, *person, act, r, &mut adoption.doors);
                }
            }
            Event::Silent { person, .. } => lines.silent(*person),
            Event::Instructions { fired, results, .. } => {
                results.iter().for_each(|r| TickLines::seated(w, r, &mut adoption));
                for ((person, act), r) in fired.iter().zip(results) {
                    book.act(w, *person, act, r, &mut adoption.doors);
                }
            }
            _ => {}
        }
        if let Event::TickClosed { tick, epoch, digest, .. } = e {
            if let Some(prev) = held.take() {
                if let Err(err) = write(&mut days, &prev) {
                    failure.get_or_insert(err);
                }
            }
            lines.close(&mut adoption);
            held = Some(snapshot(
                w,
                *tick,
                &std::mem::take(&mut today),
                &std::mem::take(&mut expired_today),
                &std::mem::take(&mut draws_today),
            ));
            expired_at_close = expired_ids(w);
            opened_since = false;
            ticks.push(json!({ "tick": tick, "epoch": epoch, "digest": digest }));
        } else if let Some(v) = event_view(e) {
            if matches!(e, Event::TickOpened { .. }) {
                expired_today = expired_ids(w).difference(&expired_at_close).copied().collect();
                draws_today = draws_at(w);
                lines.open(w);
                // What happened between the last close and this opening — a
                // resume's `ModelChanged` — belongs to the day it followed.
                if let (Some(last), false) = (held.as_mut(), opened_since) {
                    if let Some(events) = last["events"].as_array_mut() {
                        events.extend(std::mem::take(&mut today));
                    }
                }
                opened_since = true;
            }
            today.push(v);
        }
    };
    let (manifest, r) = replay_each(dir, None, &mut each)?;
    if let Some(f) = failure {
        return Err(f);
    }
    adoption.arrived = r
        .world
        .persons
        .iter()
        .filter(|p| p.introduced_by.is_none() && p.joined_tick > 0 && p.joined_tick <= r.world.tick)
        .count() as u64;
    // **A day that never closed is still a day.** A run ends on a violated
    // invariant without closing the day it failed on: that day is written, and
    // marked, or the violation would vanish from the one thing people watch.
    // Events after the last close that opened no day — a run ending on its
    // budget — are the last closed day's.
    match (held.take(), today.is_empty(), opened_since) {
        (Some(mut last), false, false) => {
            if let Some(events) = last["events"].as_array_mut() {
                events.extend(std::mem::take(&mut today));
            }
            write(&mut days, &last)?;
        }
        (held, _, _) => {
            if let Some(last) = held {
                write(&mut days, &last)?;
            }
            if !today.is_empty() {
                lines.close(&mut adoption);
                let mut snap = snapshot(&r.world, r.world.tick, &today, &expired_today, &draws_today);
                snap["unclosed"] = json!(true);
                write(&mut days, &snap)?;
                ticks.push(json!({ "tick": r.world.tick, "epoch": r.world.st().epoch, "digest": Value::Null }));
            }
        }
    }
    days.flush().map_err(|e| e.to_string())?;
    drop(days);

    std::fs::write(
        out_dir.join("run.json"),
        serde_json::to_vec(&run_view(&manifest, &r.world, &ticks, &adoption)).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;

    let exchanges = tape::read_exchanges(dir)?;
    let named: std::collections::BTreeSet<u64> = r
        .events
        .iter()
        .filter_map(|e| match e {
            Event::Day { exchange, .. } => Some(*exchange),
            Event::CardWritten { exchange, .. } => *exchange,
            _ => None,
        })
        .collect();
    let mut lives: Vec<Vec<Value>> = vec![Vec::new(); r.world.persons.len()];
    for x in exchanges.iter().filter(|x| named.contains(&x.id)) {
        if let Some(life) = lives.get_mut(x.person) {
            life.push(life_entry(x));
        }
    }
    for (i, life) in lives.iter().enumerate() {
        std::fs::write(
            out_dir.join("lives").join(format!("{i}.json")),
            serde_json::to_vec(life).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(format!(
        "{} day(s), {} person(s) indexed into {}\n{}\n{}",
        ticks.len(),
        r.world.persons.len(),
        out_dir.display(),
        adoption.line(),
        adoption.doors.line()
    ))
}

/// **Every key `index` can write**, for `scripts/civitas-shape.py`: a world at
/// genesis with a word said on the square and in private, one event of every
/// kind with an act of every result, a run view and a life entry — built from
/// the functions `build` uses, so the answer is what the index writes and not a
/// list somebody keeps.
pub fn shape(cfg: &crate::config::RunConfig) -> Result<String, String> {
    use crate::acts::{ActResult, Ask, Instruction, Side};
    use crate::event::Usage;
    let cards = crate::config::load_cards(cfg)?;
    let genesis = crate::world::genesis(cfg, &cards);
    let mut w = World::found(cfg, &genesis)?;
    // A contract and a stake, earned the only way one is: a founder lends, the
    // debtor repays by a sale to them.
    let (creditor, debtor) = (w.persons[0].key, w.persons[1].key);
    let lend = edet_state::tx::Tx::Sale {
        seller: edet_state::types::Party::Member(0),
        buyer: edet_state::types::Party::Member(1),
        amount: 10.0,
        maturity_epochs: w.st().params.min_maturity_epochs,
        arb: None,
        offline: None,
    };
    w.d.0
        .apply(lend, &[creditor, debtor])
        .map_err(|e| format!("shape: the lend was refused: {}", e.0))?;
    let repay = edet_state::tx::Tx::repayment(1, 0, 10.0);
    w.d.0
        .apply(repay, &[creditor, debtor])
        .map_err(|e| format!("shape: the repayment was refused: {}", e.0))?;
    w.square
        .push(crate::world::Said { seq: 1, tick: 0, person: 0, text: String::new() });
    w.settled.push(crate::world::Settled {
        person: 0,
        buyer: 0,
        seller: 1,
        amount: 1,
        paid: true,
        declined: true,
        owed: 1,
    });
    w.traded.push(crate::world::Traded {
        person: 0,
        buyer: 0,
        seller: 1,
        amount: 1,
        recorded: true,
        declined: true,
        cash_short: false,
        or: Some(1),
        refs: vec![String::new()],
        contracts: vec![0],
        off_edet: 1,
        buyer_held: Some(crate::world::Held { short: 1, goods_cost: 1, ious: 1, next_income: 1, days_to_income: 1 }),
        price_ppm: Some(1),
        restock: true,
    });
    w.lost.push(crate::world::Lost {
        person: 0,
        buyer: 1,
        seller: 0,
        asked: 2,
        supplied: 1,
        short: crate::world::stock::Short::Goods,
    });
    w.sales.push(crate::world::Sale {
        tx_id: String::new(),
        seller: 0,
        buyer: 1,
        amount: 4,
        netted: 1,
        balance: 1,
        covered: 1,
        iou: 1,
        contract: Some(0),
        paid_down: vec![(0, 1)],
        supported: vec![(1, 1)],
        bill: Some(1),
    });
    w.bills.push(crate::world::Billed {
        person: 1,
        anchor: 0,
        amount: 1,
        day: 0,
        unbooked: Some(crate::world::Unbooked::Lapsed),
        on_note: true,
        recorded: true,
        declined: true,
        cash_short: false,
        cash: 1,
        arrears: 0,
        refs: vec![String::new()],
        contracts: vec![0],
    });
    w.mail
        .push(crate::world::Mail { seq: 2, tick: 0, from: 0, to: 1, text: String::new() });
    let acts = [
        Act::Offer {
            ask: Ask::Lend {
                creditor: Side::Member(0),
                debtor: Side::Newcomer { owner: 0, n: 0 },
                amount_minor: 1,
                term: 30,
            },
            required: Vec::new(),
            nonce: String::new(),
            not_after_epoch: 0,
            newcomer: Some(0),
        },
        Act::Solo { ask: Ask::Exit },
        Act::Sign { digest: String::new() },
        Act::Decline { digest: String::new() },
        Act::PayCash { to: 1, amount_minor: 1, note: String::new() },
        Act::Post { text: String::new() },
        Act::Message { to: 1, text: String::new() },
        Act::Diary { text: String::new() },
        Act::SetInstruction { instruction: Instruction::AcceptFrom { member: 1, max_amount_minor: 1 } },
        Act::RevokeInstruction { id: 1 },
    ];
    // Every ask a member can make, not only the lend and the exit the acts
    // above happen to carry. An ask's own fields are written into a day's acts
    // — a sale's `seller` and `buyer`, a proposal's `key` — so a variant this
    // sample never takes is a field the player may read and this answer never
    // names, which is the one thing `civitas-shape.py` exists to catch. Each
    // is paired with a result below, because `zip` drops whatever the shorter
    // side does not reach.
    let asks = [
        Ask::Sell { seller: Side::Member(0), buyer: Side::Member(1), amount_minor: 1, term: 30 },
        Ask::Sell { seller: Side::Member(0), buyer: Side::Person(1), amount_minor: 1, term: 30 },
        Ask::Repay { contract: 0, amount_minor: 1 },
        Ask::Extend { contract: 0, new_maturity_epoch: 1 },
        Ask::Declare { seed_minor: 1 },
        Ask::Propose {
            proposal: edet_state::types::ProposalKind::ParamChange {
                key: edet_state::types::ParamKey::RiskK,
                value: 1.0,
            },
        },
        Ask::Assent { proposal: 0 },
        Ask::ListBeneficiaries { entries: vec![(1, 1.0)] },
        Ask::RegisterGuardians { guardians: vec![1], threshold: 1, veto_window_epochs: 1 },
    ];
    // A proposal is an ask with an enum inside it, externally tagged: a
    // `Redenominate` writes `num` and `den` where a `ParamChange` writes `key`
    // and `value`, and sampling one variant named neither of the others. The
    // same holds for an instruction, every policy with its own payload.
    // Under-sampling one level down is the same defect as under-sampling the
    // asks, one level in.
    use edet_state::types::{ParamKey, ProposalKind};
    let proposals = [
        ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 },
        ProposalKind::Redenominate { num: 1, den: 1 },
        ProposalKind::Suspend { member: 1 },
        ProposalKind::Unsuspend { member: 1 },
        ProposalKind::ValidatorPower { member: 1, power: 1 },
        ProposalKind::SeedAmendment { amount: 1.0 },
    ];
    let instructions = [Instruction::AcceptFrom { member: 1, max_amount_minor: 1 }];
    let acts: Vec<Act> = acts
        .into_iter()
        .chain(asks.into_iter().map(|ask| Act::Solo { ask }))
        .chain(
            proposals
                .into_iter()
                .map(|proposal| Act::Solo { ask: Ask::Propose { proposal } }),
        )
        .chain(instructions.into_iter().map(|instruction| Act::SetInstruction { instruction }))
        .collect();
    let digest = "0".repeat(64);
    let mut results = vec![
        ActResult::Opened { digest: digest.clone() },
        ActResult::Signed { digest: digest.clone() },
        ActResult::Applied { tx_id: String::new(), contract: Some(0), seated: vec![0] },
        ActResult::Refused { code: String::new() },
        ActResult::Rejected { reason: String::new() },
        ActResult::Kept { digest: digest.clone() },
        ActResult::Declined { digest },
        ActResult::Paid,
        ActResult::Said,
        ActResult::InstructionSet { id: 1 },
        ActResult::InstructionRevoked { id: 1 },
    ];
    results.extend(std::iter::repeat_n(
        ActResult::Applied { tx_id: String::new(), contract: Some(0), seated: vec![0] },
        acts.len() - results.len(),
    ));
    let paired: Vec<(Act, ActResult)> = acts.iter().cloned().zip(results.iter().cloned()).collect();
    let events = [
        Event::TickOpened { tick: 1, epoch: 1, schedule: vec![0] },
        Event::CardWritten {
            tick: 1,
            person: 0,
            name: String::new(),
            card: String::new(),
            tier: cfg.default_tier,
            exchange: Some(0),
        },
        Event::Day {
            tick: 1,
            person: 0,
            exchange: 0,
            acts: acts.to_vec(),
            results: results.clone(),
            refused: paired.clone(),
            seen: None,
            usage: Usage::default(),
        },
        Event::Silent { tick: 1, person: 0, reason: String::new(), usage: Usage::default() },
        Event::Instructions { tick: 1, fired: acts.iter().cloned().map(|a| (0, a)).collect(), results },
        Event::Violation {
            tick: 1,
            person: Some(0),
            act: String::new(),
            tx: String::new(),
            signers: vec![0],
            invariant: String::new(),
        },
        Event::ModelChanged { tick: 1, from: String::new(), to: String::new() },
        Event::Ended { tick: 1, reason: String::new() },
        Event::Reopened { tick: 1, cap_dollars: 0.0, spent: 0.0 },
    ];
    let views: Vec<Value> = events.iter().filter_map(event_view).collect();
    let draws = vec![json!({ "person": 0, "buy_from": [1, 1], "sell_to": [1, 1] })];
    let mut snap = snapshot(&w, 0, &views, &[0], &draws);
    snap["unclosed"] = json!(true);
    let manifest = tape::Manifest {
        tape_format: tape::TAPE_FORMAT,
        config: cfg.clone(),
        backend: String::new(),
        model: String::new(),
        knowledge: Vec::new(),
        not_a_run: true,
    };
    w.ended = Some(String::new());
    for p in &mut w.persons {
        p.retired = Some(String::new());
    }
    let run = run_view(&manifest, &w, &[json!({ "tick": 0, "epoch": 0, "digest": Value::Null })], &Adoption::default());
    let life = life_entry(&tape::Exchange {
        id: 0,
        person: 0,
        tick: 0,
        what: tape::ExchangeKind::Day,
        messages: vec![json!({ "role": "user", "content": [
            { "type": "text", "text": "" },
            { "type": "tool_use", "id": "", "name": "", "input": {} },
            { "type": "tool_result", "tool_use_id": "", "content": "", "is_error": false },
        ] })],
        reasoning: Vec::new(),
    });
    serde_json::to_string_pretty(&json!({ "run": run, "day": snap, "life": life })).map_err(|e| e.to_string())
}
