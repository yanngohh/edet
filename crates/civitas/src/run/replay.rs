//! Replaying a tape into a world: the whole run, each day in turn, or up to where a resumed run continues.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use crate::event::{Event, Usage};
use crate::session;
use crate::tape::{self, Exchange, Manifest};
use crate::world::World;

/// Everything a tape holds, replayed into a world, with each person's life.
pub struct Replayed {
    pub world: World,
    /// The world at the open tick's opening, where the tape ends inside a tick
    /// that had already applied a day.
    pub opening: Option<Box<World>>,
    pub lives: Vec<Vec<Value>>,
    pub events: Vec<Event>,
    pub next_exchange: u64,
    pub done_today: Vec<usize>,
    pub open_day: bool,
    /// Every token the tape's days and silences were charged for.
    pub usage: Usage,
}

pub fn replay(dir: &Path, until: Option<u64>) -> Result<(Manifest, Replayed), String> {
    replay_each(dir, until, &mut |_, _| {})
}

/// The same, calling `each` with the world after every event is applied.
pub fn replay_each(
    dir: &Path,
    until: Option<u64>,
    each: &mut dyn FnMut(&World, &Event),
) -> Result<(Manifest, Replayed), String> {
    replay_inner(dir, until, false, each)
}

/// The replay a RESUME needs, which is the only one that keeps a tick's
/// opening world: reading a tape to index, report or price it never asks for
/// one, and a clone of the world at every tick is not free.
pub(super) fn replay_to_continue(dir: &Path) -> Result<(Manifest, Replayed), String> {
    replay_inner(dir, None, true, &mut |_, _| {})
}

fn replay_inner(
    dir: &Path,
    until: Option<u64>,
    keep_opening: bool,
    each: &mut dyn FnMut(&World, &Event),
) -> Result<(Manifest, Replayed), String> {
    let manifest = tape::read_manifest(dir)?;
    let events = tape::read_events(dir)?;
    let exchanges = tape::read_exchanges(dir)?;
    let next_exchange = exchanges.iter().map(|x| x.id + 1).max().unwrap_or(0);
    let by_id: BTreeMap<u64, &Exchange> = exchanges.iter().map(|x| (x.id, x)).collect();
    let first = events.first().ok_or("the tape holds no events")?;
    let mut world = World::found(&manifest.config, first)?;
    let mut lives: Vec<Vec<Value>> = vec![Vec::new(); world.persons.len()];
    let mut done_today = Vec::new();
    let mut open_day = false;
    let mut usage = Usage::default();
    // A tick's opening world, kept only while a tick is open and only once a
    // day of it has been applied: the rest of an interrupted tick reads this
    // and not the world those days moved.
    let mut opening: Option<Box<World>> = None;
    let mut applied = 1;
    for e in events.iter().skip(1) {
        if let (Some(u), Event::TickOpened { tick, .. }) = (until, e) {
            if *tick > u {
                break;
            }
        }
        world.apply(e)?;
        each(&world, e);
        applied += 1;
        lives.resize(world.persons.len(), Vec::new());
        match e {
            Event::TickOpened { .. } => {
                open_day = true;
                done_today.clear();
                // Only a resume of a run whose days are lived together can
                // ever read it.
                if keep_opening && manifest.config.concurrency != 0 {
                    opening = Some(Box::new(world.clone()));
                }
            }
            Event::Day { person, exchange, acts, tick, usage: u, .. } => {
                usage.add(u);
                let x = by_id
                    .get(exchange)
                    .ok_or(format!("day of person {person} names exchange {exchange}, which the tape does not hold"))?;
                let kept = crate::tools::kept_in(&x.messages);
                if kept != acts.len() {
                    return Err(format!(
                        "day {tick}, person {person}: its exchange kept {kept} act(s) and its event records {}",
                        acts.len()
                    ));
                }
                lives[*person].extend(if manifest.config.fold_answers {
                    session::folded(&x.messages)
                } else {
                    x.messages.clone()
                });
                done_today.push(*person);
            }
            Event::Silent { person, usage: u, .. } => {
                usage.add(u);
                done_today.push(*person);
            }
            Event::TickClosed { .. } => {
                open_day = false;
                opening = None;
            }
            _ => {}
        }
    }
    let events = events.into_iter().take(applied).collect();
    // Nothing of this tick has been applied, so the world IS its opening.
    if done_today.is_empty() {
        opening = None;
    }
    Ok((manifest, Replayed { world, opening, lives, events, next_exchange, done_today, open_day, usage }))
}
