//! The part of the adoption count one day holds: `TickLines` gathers the day's trade lines and folds them into
//! the total when the day closes.

use crate::acts::Act;
use crate::world::World;

use super::doors::Adoption;

/// The tick's part of the adoption count, folded into the total at its close.
#[derive(Default)]
pub(super) struct TickLines {
    /// Whom each person's trades of the day name.
    money: Vec<Vec<usize>>,
    member: Vec<bool>,
    lived: std::collections::BTreeSet<usize>,
    lines: Vec<(usize, usize)>,
    offered: std::collections::BTreeSet<(usize, usize)>,
    cash: std::collections::BTreeSet<(usize, usize)>,
}

impl TickLines {
    pub(super) fn open(&mut self, w: &World) {
        self.money = (0..w.persons.len())
            .map(|i| w.trades_of(i).iter().map(|t| t.other).collect())
            .collect();
        self.member = w.persons.iter().map(|p| p.member.is_some()).collect();
        self.lived.clear();
        self.lines.clear();
        self.offered.clear();
        self.cash.clear();
    }

    fn is_member(&self, i: usize) -> bool {
        self.member.get(i).copied().unwrap_or(false)
    }

    pub(super) fn day(
        &mut self,
        w: &World,
        person: usize,
        acts: &[Act],
        results: &[crate::acts::ActResult],
        a: &mut Adoption,
    ) {
        use crate::acts::ActResult;
        // The lines are the note's on the member's own day (`World::own_day`):
        // its first session of the tick, scheduled. A notified session's note
        // carries none of them.
        let own_day = self.lived.insert(person) && w.schedule.contains(&person);
        if own_day && self.is_member(person) {
            for &j in self.money.get(person).into_iter().flatten() {
                if !self.is_member(j) {
                    self.lines.push((person, j));
                }
            }
        }
        for (act, r) in acts.iter().zip(results) {
            match (act, r) {
                (Act::Offer { ask, .. }, ActResult::Opened { .. } | ActResult::Applied { .. }) => {
                    if let Some(j) = ask.person() {
                        self.offered.insert((person, j));
                    }
                    if ask.newcomer().is_some() {
                        a.strangers_minted += 1;
                    }
                }
                (Act::PayCash { to, .. }, ActResult::Paid) => {
                    self.cash.insert((person.min(*to), person.max(*to)));
                }
                _ => {}
            }
            Self::seated(w, r, a);
        }
        // A trade the town paid in cash at the end of this person's day,
        // because nobody recorded it on edet (`EconomyConfig::settle_unrecorded`),
        // is settled in cash as a hand payment is.
        for s in w.settled.iter().filter(|s| s.person == person && s.paid) {
            self.cash.insert((s.buyer.min(s.seller), s.buyer.max(s.seller)));
        }
    }

    /// A silent day is a session of its person's tick too: a session after it
    /// is not their own day.
    pub(super) fn silent(&mut self, person: usize) {
        self.lived.insert(person);
    }

    pub(super) fn seated(w: &World, r: &crate::acts::ActResult, a: &mut Adoption) {
        if let crate::acts::ActResult::Applied { seated, .. } = r {
            for m in seated {
                match w.person_of_member(*m).and_then(|p| w.persons.get(p)) {
                    Some(p) if p.introduced_by.is_some() => a.seated_minted += 1,
                    Some(p) => {
                        a.seated_from_the_town += 1;
                        a.seated_arrived += u64::from(p.joined_tick > 0);
                    }
                    None => {}
                }
            }
        }
    }

    pub(super) fn close(&mut self, a: &mut Adoption) {
        for &(i, j) in &self.lines {
            a.outsider_lines += 1;
            if self.offered.contains(&(i, j)) {
                a.offered_to_them += 1;
            } else if self.cash.contains(&(i.min(j), i.max(j))) {
                a.settled_in_cash += 1;
            } else {
                a.unanswered += 1;
            }
        }
        self.lines.clear();
    }
}
