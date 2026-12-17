//! **Who has a day today.**
//!
//! The run has one budget of days for everybody, over its whole length. Each
//! day the scheduler spends what is left spread evenly over the days left to
//! the target, less the share the run's notified days have taken of the days
//! lived so far: a person a request reached is lived again that day out of
//! the same budget, and pilot-11, paced without them, spent 81% of its days
//! by day 120 of 180 and ended on 0.12 days a member a day. It gives its days
//! to the people who have gone longest without one — a person who has never
//! had one first, and a notified session is no day of theirs
//! (`World::own_day`) — and breaks ties by a draw from the world's schedule
//! stream. The order it returns is the order days are lived and applied in,
//! which matters: priority under a binding ceiling is first-come.
//!
//! A person with no account is scheduled while an offer waits for them, and
//! otherwise only on a day something brings them to a wallet: bills they
//! cannot meet, or a community they can see settling what it owes
//! ([`World::wants_in`]). **Having had a day does not earn the next one.**
//! Under the older rule one such draw made a person a daily user for the rest
//! of the run, with nothing they could do on a ledger they had no account on:
//! pilot-4's 42 wallet-holding neighbours lived 2,656 of its 3,300 days, paid
//! cash, posted and wrote to each other. A real person without an account
//! opens the app when something asks them to, which is what the three doors
//! are. A member keeps having days, and a person whose life no longer fits the
//! model is not scheduled at all.
//!
//! **A card may be given a day on every tick** (`CardSessions::every_tick`):
//! whenever the rule above would admit its person at all, the person's day is
//! taken first out of the day's days and lived in the rule's order, so the
//! budget counts it and the pacing spreads what is left over the others.

use edet_state::types::Party;
use edet_swarm::rng::{mix, Rng};

use crate::streams;
use crate::world::World;

pub fn today(world: &World, tick: u64) -> Vec<usize> {
    let st = world.st();
    let has_a_reason = |p: &crate::world::Person| {
        p.member.is_some()
            || !world.pool.for_party(st, Party::Key(p.key)).0.is_empty()
            || world.wants_in(p.index, tick).is_some()
    };
    today_among(world, tick, &has_a_reason)
}

/// **Today's days among the people `eligible` admits**, by the rule above:
/// `today` admits members and the people something brings to a wallet;
/// `shortfall` asks it of a town where everybody holds an account.
pub fn today_among(world: &World, tick: u64, eligible: &dyn Fn(&crate::world::Person) -> bool) -> Vec<usize> {
    let cfg = &world.cfg;
    let left = cfg.turn_budget.saturating_sub(world.turns_used);
    if left == 0 {
        return Vec::new();
    }
    let eligible: Vec<usize> = world
        .persons
        .iter()
        .filter(|p| p.retired.is_none())
        // Nobody has a day in a town they have not come to yet.
        .filter(|p| p.joined_tick <= tick)
        .filter(|p| eligible(p))
        .map(|p| p.index)
        .collect();
    let days_left = cfg.target_ticks.saturating_sub(tick).saturating_add(1).max(1);
    // One rounding, down: a day left over is spent later, when the days left
    // are fewer, where one taken early comes out of the end of the run.
    let scheduled = world.turns_used - world.notified_used;
    let n = match world.turns_used {
        0 => left.div_ceil(days_left),
        lived => (left * scheduled / (days_left * lived)).max(1),
    };
    let n = (n as usize).min(eligible.len());
    let mut rng = Rng::seeded(mix(mix(cfg.world_seed, streams::SCHEDULE), tick));
    let mut keyed: Vec<(u64, u64, usize)> = eligible
        .into_iter()
        .map(|i| {
            // A person's days are their own days: a notified session is no
            // day of theirs (`World::own_day`).
            let since = world.persons[i].last_own_day.map(|t| t + 1).unwrap_or(0);
            (since, rng.next(), i)
        })
        .collect();
    keyed.sort_unstable();
    // A card given a day on every tick (`CardSessions::every_tick`) takes one
    // of today's days first, and the rest go by the rule; the day is lived in
    // the rule's order.
    let daily = |i: usize| cfg.every_tick(&world.persons[i].card_name);
    let mut today: Vec<(u64, u64, usize)> = keyed.iter().filter(|k| daily(k.2)).take(n).copied().collect();
    let room = n - today.len();
    today.extend(keyed.iter().filter(|k| !daily(k.2)).take(room).copied());
    today.sort_unstable();
    today.into_iter().map(|(_, _, i)| i).collect()
}
