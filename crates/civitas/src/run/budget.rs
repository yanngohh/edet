//! What a run has spent and the cap that ends it, and what a tape cost.

use crate::config::Price;
use crate::event::{Event, Usage};

use super::Runner;

/// How a run that ended on money says so, which is the one ending a resume
/// may lift.
pub(super) const CAP_REACHED: &str = "the cap of ";

impl Runner {
    /// What the tape has cost so far at the manifest's rates, or nothing where
    /// no rate is known.
    pub fn spent(&self) -> Option<f64> {
        self.cfg.model.price.as_ref().map(|p| p.cost(&self.usage))
    }

    /// **What the tape has cost so far, said with the rates it was computed
    /// at** (`Price::rates`), and against the cap where there is one: the
    /// day line's figure, and every other the run prints. Empty where no rate
    /// is known.
    pub fn bill(&self) -> String {
        let Some(price) = &self.cfg.model.price else { return String::new() };
        let d = price.cost(&self.usage);
        match self.cfg.cap_dollars {
            cap if cap > 0.0 => format!("${d:.2} of ${cap:.2} {}", price.rates()),
            _ => format!("${d:.2} so far {}", price.rates()),
        }
    }

    pub(super) fn bill_so_far(&self) -> String {
        match self.bill() {
            b if b.is_empty() => b,
            b => format!(" ({b})"),
        }
    }

    /// Whether the bill has reached the cap. A run with no cap, or no price,
    /// is never capped.
    fn capped(&self) -> bool {
        self.cfg.cap_dollars > 0.0 && self.spent().is_some_and(|d| d >= self.cfg.cap_dollars)
    }

    /// End the run on the cap, if the bill has reached it: the tape then says
    /// so, exactly as it says when the budget of days is spent.
    pub(super) fn end_if_capped(&mut self) -> Result<bool, String> {
        if self.world.ended.is_some() || !self.capped() {
            return Ok(false);
        }
        let rates = self.cfg.model.price.as_ref().map(|p| p.rates()).unwrap_or_default();
        let reason = format!(
            "{CAP_REACHED}${:.2} is reached: ${:.2} spent {rates}",
            self.cfg.cap_dollars,
            self.spent().unwrap_or(0.0)
        );
        self.record(Event::Ended { tick: self.world.tick, reason: reason.clone() })?;
        self.world.ended = Some(reason);
        Ok(true)
    }

    /// **Continue a run that ended at its cap, under this higher cap.** The
    /// tape records the decision; a cap that still stands below what was spent
    /// is refused, since the run would end again before living a day.
    pub fn raise_cap(&mut self, cap_dollars: f64) -> Result<(), String> {
        self.cfg.cap_dollars = cap_dollars;
        self.cfg.check()?;
        let Some(reason) = self.world.ended.clone() else { return Ok(()) };
        if !reason.starts_with(CAP_REACHED) {
            return Err(format!("this run has ended: {reason}"));
        }
        let spent = self.spent().unwrap_or(0.0);
        if cap_dollars <= spent {
            let rates = self.cfg.model.price.as_ref().map(|p| p.rates()).unwrap_or_default();
            return Err(format!(
                "this run ended at its cap and ${spent:.2} is spent {rates}: pass --cap-dollars above that to continue"
            ));
        }
        self.record(Event::Reopened { tick: self.world.tick, cap_dollars, spent })?;
        self.world.ended = None;
        Ok(())
    }
}

/// **What the endpoint counted on a tape, and what it cost**, as `prompt
/// --dir` prints it: the tokens of every day and silence somebody spent, the
/// whole prompt of the largest single call, and, where rates are known, the
/// bill at them, said with them (`Price::rates`) and with whose they are —
/// the tape's own, recorded with the model and tier it was run on, or rates
/// given for this reading.
///
/// Counted over the days a person SPENT, which is not the days a person KEPT:
/// a day whose call failed partway had already paid for the calls before it,
/// and it leaves no life behind. A scripted tape counts its calls and no
/// tokens: there is nothing to report and nothing to price, and this is
/// empty.
pub fn cost_table(events: &[Event], persons: usize, price: Option<&Price>, whose: &str) -> String {
    let mut u = Usage::default();
    let mut turns = 0u64;
    let mut ticks = 0u64;
    for e in events {
        match e {
            Event::Day { usage, .. } | Event::Silent { usage, .. } => {
                u.add(usage);
                turns += 1;
            }
            Event::TickClosed { .. } => ticks += 1,
            _ => {}
        }
    }
    let counted = u.input_tokens + u.output_tokens + u.cache_read_input_tokens + u.cache_creation_input_tokens;
    if counted == 0 || turns == 0 {
        return String::new();
    }
    let each = |n: u64| n / turns;
    let mut out = format!("\nwhat the endpoint counted, over {} call(s) in {turns} day(s) somebody spent\n", u.calls);
    for (name, n) in [
        ("input, fresh", u.input_tokens),
        ("input, from the cache", u.cache_read_input_tokens),
        ("input, written to it", u.cache_creation_input_tokens),
        ("output", u.output_tokens),
    ] {
        out.push_str(&format!("  {name:<22} {n:>12}  {:>8} a person-day\n", each(n)));
    }
    out.push_str(&format!(
        "  {:<22} {:>12}  the whole prompt of one call, fresh, cached and written\n",
        "largest call's input", u.largest_call_input_tokens
    ));
    let Some(price) = price else {
        out.push_str("  --price IN,OUT,READ,WRITE (dollars a million) prices it\n");
        return out;
    };
    let bill = price.cost(&u);
    out.push_str(&format!("  {:<22} {:>12}  {}, {whose}\n", "a bill of", format!("${bill:.2}"), price.rates()));
    out.push_str(&format!(
        "  {:<22} {:>12}  over {persons} person(s)\n",
        "a person-day cost",
        format!("${:.4}", bill / turns as f64),
    ));
    if ticks > 0 {
        out.push_str(&format!(
            "  {:<22} {:>12}  over {ticks} day(s) of the community\n",
            "a day of it cost",
            format!("${:.4}", bill / ticks as f64)
        ));
    }
    out
}
