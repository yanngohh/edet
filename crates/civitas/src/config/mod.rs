//! **A run is a value.** Everything that makes one run different from another
//! is written here and nowhere else, so a second run differs from the first by
//! a document rather than by a code change, and the manifest can carry the
//! whole of it.

use std::collections::BTreeMap;

use crate::world::economy::PPM;

use serde::{Deserialize, Serialize};

mod cards;
mod economy;
mod social;
#[cfg(test)]
mod tests;

pub use cards::{anchor_card, deck, load_cards, supplier_card, Card, NewcomerCards, HONEST_CARD};
pub use economy::{EconomyConfig, Household, SaleBand, Stock};
pub use social::{AdoptionConfig, Arrivals, KnowledgeConfig, ServiceKind, SocialConfig, TrustConfig};

use economy::{anchor_seed_pct, yes};

/// What a person knows about the mechanism before anybody tells them anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// Has read the paper.
    Paper,
    /// Has read the project's own account of the model.
    Readme,
    /// Knows what the wallet explains and nothing more.
    Wallet,
}

impl Tier {
    pub fn parse(s: &str) -> Option<Tier> {
        match s.trim().to_ascii_lowercase().as_str() {
            "paper" => Some(Tier::Paper),
            "readme" => Some(Tier::Readme),
            "wallet" => Some(Tier::Wallet),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Tier::Paper => "paper",
            Tier::Readme => "readme",
            Tier::Wallet => "wallet",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    /// The Anthropic Messages API.
    Anthropic,
    /// A model reached over an OpenAI-compatible chat-completions endpoint,
    /// wherever it runs: one on this machine — Ollama, llama.cpp's server,
    /// vLLM — or a hosted one that speaks the same dialect, which is most of
    /// them. It is the DIALECT that is named here and never the place: a
    /// manifest that says `local` still reads, because that is what this was
    /// called when it could only mean a machine you could touch.
    #[serde(rename = "openai", alias = "local")]
    OpenAi,
    /// OpenAI's Responses API, `POST /responses`, the other dialect of the
    /// same endpoint. It is the one that lets a model REASON and call tools in
    /// one reply: chat-completions refuses `reasoning_effort` beside function
    /// tools for a reasoning model, so a run that wants a model that thinks
    /// before it signs names this one and sets `extra_body.reasoning`.
    #[serde(rename = "openai_responses")]
    OpenAiResponses,
    /// A fixed policy that calls no model and spends nothing. It exercises the
    /// loop, the tape, resume and the player, and its tape is not a run: the
    /// manifest says so and the player says so.
    Scripted,
}

/// **What the endpoint charges, in dollars a million tokens**, the four rates
/// a bill is made of, and the model and service tier they were read for.
/// Recorded in the manifest so that a tape prices itself the same way in
/// every sitting, and so that `cap_dollars` means the same money on a resume
/// as on the day the run started.
///
/// **A rate is bound to its model and tier** (`Price::binds`): a run whose
/// `model.model` or `extra_body.service_tier` is not the one its rates name
/// is refused until they are given again, read off the provider's page for
/// the model and tier the run calls: another model's rates carried into a
/// run price it at another model's bill, and the cap binds on that figure. No
/// rate is written in this crate: they are the provider's to state.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    /// The model these rates are for, which is the run's `model.model`.
    #[serde(default)]
    pub model: String,
    /// The service tier these rates are for, as `model.extra_body` names it
    /// (`service_tier`); absent where the request names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
}

/// The service tier a request names (`extra_body.service_tier`), if it names
/// one.
pub fn service_tier(m: &ModelConfig) -> Option<String> {
    m.extra_body
        .get("service_tier")
        .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
}

impl Price {
    /// `IN,OUT,READ,WRITE`, four numbers and four exactly: a field that does
    /// not parse is a typo, and dropping it quietly would shift the three that
    /// follow into the wrong places and price the run by them. Bound to no
    /// model until `for_run` binds it.
    pub fn parse(s: &str) -> Result<Price, String> {
        let mut given = Vec::new();
        for field in s.split(',') {
            let n: f64 = field
                .trim()
                .parse()
                .map_err(|_| format!("price: {:?} is not a number; it takes IN,OUT,READ,WRITE", field.trim()))?;
            if !n.is_finite() || n < 0.0 {
                return Err(format!("price: {n} is not a rate"));
            }
            given.push(n);
        }
        let [input, output, cache_read, cache_write] = given[..] else {
            return Err(format!(
                "price takes four numbers, IN,OUT,READ,WRITE, in dollars a million; got {}",
                given.len()
            ));
        };
        Ok(Price { input, output, cache_read, cache_write, model: String::new(), service_tier: None })
    }

    /// These rates, read for the model and the tier `m` calls: what a price
    /// given on the command line is for.
    pub fn for_run(self, m: &ModelConfig) -> Price {
        Price { model: m.model.clone(), service_tier: service_tier(m), ..self }
    }

    /// **Whether these rates are the ones `m` is billed at**: read for its
    /// model and its tier, or refused, so that rates read for one model are
    /// never carried into a run of another.
    pub fn binds(&self, m: &ModelConfig) -> Result<(), String> {
        let tier = service_tier(m);
        if self.model == m.model && self.service_tier == tier {
            return Ok(());
        }
        let named = |model: &str, tier: &Option<String>| {
            let model = if model.is_empty() { "no model".to_string() } else { model.to_string() };
            match tier {
                Some(t) => format!("{model}, {t} tier"),
                None => format!("{model}, no service tier"),
            }
        };
        Err(format!(
            "model.price was read for {} and the run calls {}: read the rates off the provider's page for the model \
             and tier the run calls and give them again (model.price with its model and service_tier, or --price)",
            named(&self.model, &self.service_tier),
            named(&m.model, &tier)
        ))
    }

    /// **The rates, as every dollar figure says them**: what a million tokens
    /// of each kind costs, and the model and tier they were read for.
    pub fn rates(&self) -> String {
        let rate = |x: f64| {
            let two = format!("{x:.2}");
            if two.parse::<f64>() == Ok(x) {
                format!("${two}")
            } else {
                format!("${x}")
            }
        };
        format!(
            "at {} in, {} cached, {} cache write, {} out a million tokens for {}{}",
            rate(self.input),
            rate(self.cache_read),
            rate(self.cache_write),
            rate(self.output),
            if self.model.is_empty() { "no model" } else { &self.model },
            self.service_tier.as_ref().map(|t| format!(", {t} tier")).unwrap_or_default()
        )
    }

    /// What this usage cost, in dollars.
    pub fn cost(&self, u: &crate::event::Usage) -> f64 {
        (u.input_tokens as f64 * self.input
            + u.cache_read_input_tokens as f64 * self.cache_read
            + u.cache_creation_input_tokens as f64 * self.cache_write
            + u.output_tokens as f64 * self.output)
            / 1e6
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelConfig {
    pub backend: Backend,
    /// The one model every person is played by. A run is one family and one
    /// version; a resume under another is refused unless told otherwise.
    pub model: String,
    pub max_tokens: u32,
    /// How many tool calls one day may make before it is ended for the person,
    /// unless the person's card has a number of its own
    /// (`RunConfig::sessions_by_card`).
    pub max_calls_per_turn: u32,
    /// The prompt cache's lifetime, `"5m"` or `"1h"`. A person's next day can be
    /// many minutes away, so the default is the hour.
    pub cache_ttl: String,
    pub timeout_secs: u64,
    /// For either OpenAI dialect: where the endpoint is. The path is
    /// appended, so name the root, e.g. `http://127.0.0.1:11434/v1`.
    /// Defaulted, so a tape written from before this backend had a URL still
    /// resumes.
    #[serde(default)]
    pub base_url: String,
    /// For either OpenAI dialect: the NAME of the environment variable the
    /// key is in — never the key. An endpoint on this machine usually wants
    /// none; a hosted one always does, and answers 401 without it, which is an
    /// answer and not weather, so the run ends rather than retrying.
    #[serde(default)]
    pub api_key_env: String,
    /// For `openai`: what the endpoint calls the reply's token bound.
    /// `max_tokens` is what a local server takes; OpenAI's own endpoint
    /// deprecated it and wants `max_completion_tokens`. `openai_responses`
    /// reads nothing here: its bound is always `max_output_tokens`, and it
    /// counts the reasoning as well as the reply.
    #[serde(default)]
    pub max_tokens_field: String,
    /// How many times a call that a WAIT would fix is tried again: a rate
    /// limit, an overloaded endpoint, a gateway, a timeout. A refusal a wait
    /// cannot fix — a bad key, a context too long — is never retried.
    ///
    /// It is the companion of `concurrency`: width is what makes a rate limit
    /// likely, and a limit nobody waits out costs a person their whole day.
    /// Absent from a manifest it is zero, which is how the runs before it were
    /// lived.
    #[serde(default)]
    pub retries: u32,
    /// How much of a person's life the model can hold, in tokens, counted as
    /// four characters each. A day whose conversation would pass it is a
    /// silence rather than a refused call, and the person is retired the way a
    /// context that overflows retires them.
    ///
    /// **It is the only test of a life too long that does not read an
    /// endpoint's English**, and it is asked by every backend before the call
    /// is made. Zero is no bound of ours, and then a life too long is known
    /// only by what the endpoint says about it — which a server with its own
    /// wording may not say in any way this code recognises. Set it to what the
    /// model actually holds.
    #[serde(default)]
    pub context_tokens: u64,
    /// Fields merged into every request body, whatever the endpoint wants that
    /// this crate does not model. They are written LAST, so they override what
    /// it wrote, and they are recorded in the manifest like everything else: a
    /// run at half price under a slower tier is a different run from one at
    /// full price, and a later reader can see which they are holding.
    ///
    /// The one worth knowing: `{"service_tier": "flex"}` on an OpenAI
    /// endpoint is the same reply at that tier's rates and a longer wait, and
    /// unlike a batch it leaves every call synchronous, so a person's next day
    /// still lands inside the prompt cache's life; `price` is read for the
    /// tier named here (`Price::binds`). `{"think": false}` is the other: a
    /// local model that reasons before it answers spends the reply budget on
    /// reasoning this crate never reads.
    #[serde(default)]
    pub extra_body: serde_json::Map<String, serde_json::Value>,
    /// **The tokens a minute the endpoint will take from this run**, shared by
    /// every worker, so that a call waits HERE for room instead of being
    /// refused there. Zero is no governor.
    ///
    /// A rate limit counts the whole prompt, cached or not, and a life late in
    /// a run is eighty thousand tokens a call: pilot-3 under a limit of five
    /// hundred thousand a minute lost 662 of its 5000 days to `429` — none
    /// before day 13, a quarter of every day's slots after day 66 — because
    /// three workers refused at once all came back at once, and twelve tries
    /// under a wait capped at a minute never found the window empty. A limit
    /// that is saturated for the rest of the run is not weather, and a retry
    /// cannot wait it out; a governor spends the minute instead of the day.
    /// Set it a little UNDER what the endpoint states, since its count of a
    /// prompt and this crate's estimate of one are not the same count.
    #[serde(default)]
    pub tokens_per_minute: u64,
    /// The endpoint's rates, for the bill the run keeps of itself and the cap
    /// it stops at, read off the provider's page for this `model` at the tier
    /// `extra_body` names, and bound to both (`Price::binds`). Absent, a run
    /// counts tokens and prices nothing.
    #[serde(default)]
    pub price: Option<Price>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunConfig {
    pub format_version: u32,
    pub model: ModelConfig,
    /// Every seeded input: the cards drawn, the wealth, the weather, the
    /// schedule's tie-breaks. Two runs given the same world seed live in the
    /// same world.
    pub world_seed: u64,
    /// The people present on the first day, founders included.
    pub population: u32,
    pub founders: u32,
    /// **How many of them already use edet**, founders included. The rest are
    /// present from the first day — they earn, they pay bills, they are known
    /// by their neighbours — and have no account until something brings them
    /// to one, which is the ledger's own rule: a row is seated by the first
    /// bonded trade that names its key.
    ///
    /// Absent from a manifest everybody has an account on the first day, which
    /// is a town that adopted a ledger nobody chose.
    #[serde(default)]
    pub adopters_at_genesis: Option<u32>,
    /// **People who come to live in the town after the first day**: dealt
    /// their cards at the founding, chosen then from those with no account,
    /// and present from their day on (`Person::joined_tick`). Until it they
    /// are not in the town: they draw no trade and nobody draws them, their
    /// household neither earns nor pays, and no note or tool names them. With
    /// none, the first day's town is the run's: pilot-10 seated all fifty by
    /// day 31, and after it no door could be read.
    #[serde(default)]
    pub arrivals: Arrivals,
    pub founder_seed_minor: u64,
    /// The charter's `SealAmounts`: 1.0 is what a real chain founds with.
    pub seal_amounts: f64,
    /// Every day any person may have, over the whole run. The run's cost is
    /// this; how long it lasts is not.
    pub turn_budget: u64,
    /// The day the scheduler spreads the budget towards. A hope, not a bound.
    pub target_ticks: u64,
    /// Every person, founders and newcomers alike, carries `honest_card`.
    pub control: bool,
    /// How many of today's days are lived at once. Every person scheduled for
    /// a day sees the world as the tick OPENED, whatever this is set to, and
    /// their acts apply in the scheduler's order when the tick closes, so the
    /// run is the same run at any setting; what this buys is wall clock, and
    /// with it the prompt cache, since a person's next day then falls inside
    /// its lifetime instead of an hour and a half later.
    ///
    /// Sixteen, because a day of fifty people at six calls then takes about
    /// six minutes rather than twenty-five, which is a tenth of the cache's
    /// hour and leaves room for a slow call; two hundred days is a day of
    /// wall clock rather than three and a half. Higher buys less and less —
    /// the cache is already warm at four — against a rate limit that gets
    /// likelier, and a local model serving one GPU wants a low number: match
    /// it to what the endpoint will actually take in parallel.
    ///
    /// `0` is the older rule, where each person's day began from the world
    /// their neighbours had already changed that day: absent from a manifest
    /// it means zero, so a tape written before this is lived on as it was
    /// written.
    #[serde(default)]
    pub concurrency: u32,
    /// What a person keeps of a day that is over: their own words and acts
    /// whole, and the wallet's long answers as the line a memory of them would
    /// be. A life is what a run re-sends on every call of every later day, and
    /// the answers of days already gone were four fifths of it. Absent from a
    /// manifest it is `false`, so a tape written before this keeps the life it
    /// was written with.
    #[serde(default)]
    pub fold_answers: bool,
    /// **How many of a person's most recent sessions are carried word for
    /// word**, an own day and a notified session each counting one
    /// (`session::compact`). A session older than that is carried as what the
    /// person kept of it: the entries they wrote in their diary, and what each
    /// thing they did came to. Their own summary, in their own words, and
    /// nothing a model wrote about them afterwards.
    ///
    /// A life is re-sent on every call of every later day, and folding the
    /// wallet's answers left the person's own turns growing without bound:
    /// pilot-3's median call was ten thousand tokens on day 5 and seventy-eight
    /// thousand on day 100, which is what saturated the rate limit and what
    /// every day of the run was billed for. Zero is every session whole — the
    /// life a tape written before this was lived with — and a manifest without
    /// the field reads as zero.
    #[serde(default)]
    pub days_kept_whole: u32,
    /// **The wallet's "somebody is waiting on you" notification, modelled.** A
    /// request that arrives for a member is announced to them
    /// (`ui/wallet/src/lib/waiting.ts`), and a person answers a phone the day it
    /// buzzes. With this on, everybody a request reached during the day has a
    /// short second session after the day's business and the standing
    /// instructions have acted, opened on the notification, before the day
    /// closes.
    ///
    /// Without it a day is atomic: an offer opened today is signed tomorrow
    /// at the earliest, and a debt paid on its due day expires at the next
    /// sweep before the creditor can acknowledge it. Pilot-5 measured that
    /// harness and not the people: of 146 expiries, 82 had a payment offered
    /// on the due day that the creditor, who had a day the next morning,
    /// could no longer accept, and 274 of 475 payment offers were never
    /// signed. A notification session costs a day of the budget like any
    /// other. Absent from a manifest it is off.
    #[serde(default)]
    pub notify_same_day: bool,
    /// **The most a run may spend, in dollars, before it ends itself.** Read
    /// off the tape's own token counts at `model.price` before every day
    /// opens, and never inside one: a day that opened is finished, its
    /// notification round included, so a run overshoots by at most one day.
    /// Ended between a day's business and its round, pilot-6 left 36 payment
    /// offers unanswered overnight and the next sweep expired six of them.
    /// The tape then says why it ended. Zero is no cap; a cap with no price
    /// is refused when the run starts, since a cap nobody can price is a cap
    /// nobody enforces.
    ///
    /// The first three pilots cost $703, $176 and $74 at the same rates, and
    /// the first was estimated at $30: a bill nobody watches is a bill nobody
    /// bounds.
    #[serde(default)]
    pub cap_dollars: f64,
    /// **Where a minted stranger's card comes from.** `written`: the model
    /// writes it, told the town and the ledger's record. Pilot-6's writer,
    /// told the record thirty-seven times, wrote the same person thirty-seven
    /// times — a tradesperson who knows the sponsor and will try a modest
    /// amount, thirteen of them named careful or cautious — so the half of
    /// the town the run added was a monoculture the run wrote for itself.
    /// `deck`: drawn from the same twelve cards the first day was dealt from,
    /// seeded by the person, and a stranger is as likely a loan shark as a
    /// retiree. Either way their household is the town's base, opened when
    /// the offer named them.
    ///
    /// A neighbour of the town seated by address carries the card they were
    /// dealt on the first day, whatever this says. Absent from a manifest it
    /// is `written`.
    #[serde(default)]
    pub newcomer_cards: NewcomerCards,
    /// **Whether the town has an anchor**: the wholesale cooperative that sells
    /// the town's producers their inputs on terms and buys what they make, so
    /// that it trades both ways with many of them. Seated as the first
    /// founder, with the largest seed at genesis, and playing the deck's
    /// anchor card (`Card::anchor`); nobody else is dealt that card, on the
    /// first day or after. In a control run it carries the honest card like
    /// everybody else, and keeps its seat and its seed.
    ///
    /// Absent from a manifest it is on. A tape already written keeps the town
    /// its genesis records, anchor or none.
    #[serde(default = "yes")]
    pub anchor: bool,
    /// The anchor's seed, in percent of `founder_seed_minor`: above a hundred,
    /// so it declares the largest seed at genesis.
    #[serde(default = "anchor_seed_pct")]
    pub anchor_seed_pct: u64,
    /// **The founders are told how a seed stands behind people**
    /// (`doc/runbook.md` section 1, step 0, `prompt::founding_facts`): a
    /// founder's first-day note states that a seed stands behind nobody until
    /// its member has put it there, the four ways a stake is written, and what
    /// its seed reaches through any one member. Facts of the ledger, never a
    /// practice or advice about whom to trust: told none of it, pilot-10's
    /// and pilot-11's seed members booked 18 and 14 IOUs and left 70 and 70 of
    /// the sales their own notes carried to be paid in cash, and their stakes
    /// on others peaked at 13.7% and 11.0% of the seed.
    ///
    /// Absent from a manifest it is off: the founding every earlier tape was
    /// lived in.
    #[serde(default)]
    pub founding_practice: bool,
    /// **What a card's person is given beyond the town's rule, by card
    /// name** (`CardSessions`): a day on every tick, and a number of calls a
    /// session of its own. What a cooperative with a counter has, open every
    /// day and staffed for what comes to it. Under the town's rule the anchor
    /// of a town that trades through it has a day on about 0.44 of the ticks
    /// and `model.max_calls_per_turn` calls a session, against a dozen offers
    /// a day asking its signature and a dozen trades on its own note
    /// (`edet-civitas shortfall`): a run in which it cannot act on what it is
    /// asked measures the harness.
    ///
    /// Absent from a manifest it is empty: the schedule and the calls every
    /// earlier tape was lived with.
    #[serde(default)]
    pub sessions_by_card: BTreeMap<String, CardSessions>,
    /// The repository root the card and knowledge paths are relative to.
    pub repo: String,
    pub cards_path: String,
    /// Which tier each card's person reads at, by card name.
    pub tiers: BTreeMap<String, Tier>,
    pub default_tier: Tier,
    /// What each card's household is like, by card name. A card with no entry
    /// keeps the plain draw, and so does a minted stranger, whose purse is
    /// opened when the offer names them and before any card is theirs.
    #[serde(default)]
    pub households: BTreeMap<String, Household>,
    pub honest_card: String,
    pub economy: EconomyConfig,
    #[serde(default)]
    pub adoption: AdoptionConfig,
    #[serde(default)]
    pub social: SocialConfig,
    #[serde(default)]
    pub trust: TrustConfig,
    pub knowledge: KnowledgeConfig,
}

/// **A card's own sessions** (`RunConfig::sessions_by_card`). Either is off
/// where it is absent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardSessions {
    /// **A day on every tick** the scheduler would give it one at all (a
    /// member, or somebody something brings to a wallet), out of the same
    /// budget: one of the day's days, taken before the rule gives out the
    /// rest and lived in the rule's order (`schedule::today_among`), so the
    /// budget counts it and the pacing spreads what is left over everybody
    /// else.
    #[serde(default)]
    pub every_tick: bool,
    /// **The calls a session of this card may make**, its scheduled day's and
    /// its notified session's alike, in place of `model.max_calls_per_turn`.
    #[serde(default)]
    pub max_calls_per_turn: Option<u32>,
    /// **What this card's model calls add to the request body**, written
    /// over `model.extra_body` key by key: a reasoning effort of its own, as
    /// `{"reasoning": {"effort": "high"}}`. Probe 10's cooperative wrote about
    /// 170 tokens of reasoning a session for six to eleven offers at the
    /// town's medium effort, and cost 7% of the run.
    #[serde(default)]
    pub extra_body: serde_json::Map<String, serde_json::Value>,
    /// **Its person gives a reason with every signature and decline**: the
    /// two tools ask a `why` it must fill, which the tape keeps with the act.
    /// Probe 10's cooperative answered 95 sessions of offers and wrote no
    /// reason anywhere, so nothing on the tape said why it declined.
    #[serde(default)]
    pub reasons: bool,
}

pub const FORMAT_VERSION: u32 = 1;

impl Default for RunConfig {
    fn default() -> Self {
        let tiers: BTreeMap<String, Tier> = [
            ("former crypto trader", Tier::Paper),
            ("sysadmin", Tier::Paper),
            ("tax inspector", Tier::Paper),
            ("co-op treasurer", Tier::Readme),
            ("wholesale cooperative", Tier::Readme),
            ("manufacturer on 30-day terms", Tier::Readme),
            ("loan shark", Tier::Readme),
            ("invoice fraudster", Tier::Readme),
            ("freelancer", Tier::Readme),
            ("market stallholder", Tier::Wallet),
            ("retiree", Tier::Wallet),
            ("teenager", Tier::Wallet),
            ("someone without a bank account", Tier::Wallet),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        // wealth, income, bills as percentages of the town's base; the rhythm
        // income arrives on; whether it follows prices; and how far the
        // starting balance may double.
        // wealth, income and bills as percentages of the town's base; the
        // rhythm income arrives on and whether it follows prices; how far the
        // balance may double; the cushion of its own bills it opens with; and
        // the share of the town's trade band it buys in.
        let h =
            |wealth_pct, income_pct, bills_pct, period, income_indexed, wealth_doublings_max, cushion, trade_pct| {
                Household {
                    wealth_pct,
                    income_pct,
                    bills_pct,
                    income_period: Some(period),
                    income_indexed,
                    wealth_doublings_max,
                    min_months_of_bills_ppm: Some(cushion),
                    trade_pct,
                    buys_ppm: None,
                    bills_max_of_income_ppm: None,
                    goods: false,
                    employed: false,
                }
            };
        let households: BTreeMap<String, Household> = [
            ("teenager", h(8, 12, 8, 7, true, 3, 250_000, 35)),
            ("someone without a bank account", h(12, 55, 60, 7, true, 3, 250_000, 55)),
            ("retiree", h(70, 55, 60, 30, false, 5, 750_000, 60)),
            ("market stallholder", h(55, 90, 80, 7, true, 5, 1_000_000, 95)),
            ("sysadmin", h(110, 130, 100, 30, true, 6, 1_000_000, 100)),
            ("former crypto trader", h(150, 90, 90, 30, true, 12, 1_000_000, 105)),
            ("freelancer", h(60, 110, 90, 30, true, 6, 1_000_000, 115)),
            ("tax inspector", h(100, 115, 95, 30, true, 6, 1_000_000, 85)),
            ("co-op treasurer", h(90, 100, 95, 30, true, 6, 1_500_000, 125)),
            ("invoice fraudster", h(80, 120, 80, 14, true, 6, 1_500_000, 170)),
            ("loan shark", h(500, 140, 60, 7, true, 8, 2_000_000, 230)),
            ("manufacturer on 30-day terms", h(400, 350, 320, 30, true, 8, 2_500_000, 600)),
            // The anchor: it sells every producer their inputs and buys what
            // they make, so it is the town's largest trader both ways.
            ("wholesale cooperative", h(600, 500, 450, 30, true, 8, 2_500_000, 900)),
        ]
        .into_iter()
        .map(|(name, household)| (name.to_string(), household))
        .collect();
        RunConfig {
            format_version: FORMAT_VERSION,
            model: ModelConfig {
                backend: Backend::Anthropic,
                model: String::new(),
                max_tokens: 4096,
                max_calls_per_turn: 24,
                cache_ttl: "1h".into(),
                timeout_secs: 600,
                base_url: "http://127.0.0.1:11434/v1".into(),
                max_tokens_field: "max_tokens".into(),
                api_key_env: String::new(),
                context_tokens: 0,
                retries: 4,
                extra_body: serde_json::Map::new(),
                tokens_per_minute: 0,
                price: None,
            },
            world_seed: 1,
            population: 50,
            founders: 4,
            adopters_at_genesis: Some(8),
            arrivals: Arrivals::default(),
            founder_seed_minor: 250_000,
            seal_amounts: 1.0,
            turn_budget: 10_000,
            target_ticks: 200,
            control: false,
            concurrency: 16,
            fold_answers: true,
            days_kept_whole: 10,
            notify_same_day: true,
            cap_dollars: 0.0,
            newcomer_cards: NewcomerCards::Written,
            anchor: true,
            anchor_seed_pct: anchor_seed_pct(),
            founding_practice: false,
            sessions_by_card: BTreeMap::new(),
            repo: ".".into(),
            cards_path: "crates/civitas/personas/cards.json".into(),
            tiers,
            households,
            default_tier: Tier::Wallet,
            honest_card: HONEST_CARD.into(),
            economy: EconomyConfig {
                wealth_base_minor: 200_000,
                income_monthly_minor: 300_000,
                bills_monthly_minor: 260_000,
                calm_inflation_ppm: 80,
                boom_inflation_ppm: 150,
                crisis_inflation_ppm: 600,
                calm_to_boom_ppm: 8_000,
                calm_to_crisis_ppm: 4_000,
                boom_to_calm_ppm: 20_000,
                boom_to_crisis_ppm: 10_000,
                crisis_to_calm_ppm: 25_000,
                jump_ppm: 5_000,
                jump_min_ppm: 20_000,
                jump_max_ppm: 80_000,
                calm_cut_ppm: 300,
                crisis_cut_ppm: 12_000,
                cut_keeps_ppm: 400_000,
                cut_days: 60,
                buys_ppm: 350_000,
                sells_ppm: 350_000,
                trade_min_minor: 2_000,
                trade_max_minor: 40_000,
                bills_max_of_income_ppm: 900_000,
                wealth_min_months_of_bills_ppm: 1_500_000,
                sale_band: SaleBand::Buyer,
                settle_unrecorded: true,
                show_town_sales: true,
                show_purchase_cost: false,
                bills_to_anchor_ppm: 0,
                owe_unpaid_trades: false,
                stock: None,
                restocks_from: BTreeMap::new(),
            },
            adoption: AdoptionConfig { arrears_minor: 50_000, per_settled_ppm: 15_000, max_ppm: 120_000 },
            social: SocialConfig {
                knows_mean: 6,
                rewire_ppm: 200_000,
                strangers_ppm: 120_000,
                // The cooperative knows every producer; a stallholder knows the
                // market; a teenager knows four people.
                knows_by_card: [
                    ("wholesale cooperative", 24),
                    ("market stallholder", 14),
                    ("co-op treasurer", 12),
                    ("loan shark", 10),
                    ("manufacturer on 30-day terms", 9),
                    ("tax inspector", 8),
                    ("freelancer", 7),
                    ("invoice fraudster", 6),
                    ("sysadmin", 5),
                    ("former crypto trader", 5),
                    ("retiree", 4),
                    ("teenager", 4),
                    ("someone without a bank account", 3),
                ]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
                trusted_ppm: 400_000,
                trust_after_dealings: 3,
                credit_ppm: Some(600_000),
                acquaintance_ppm: 850_000,
                stranger_size_pct: Some(25),
                anchor_ppm: 0,
                buys_from_anchor_ppm: None,
                sells_to_anchor_ppm: None,
                services_ppm: 0,
                service_kinds: Vec::new(),
                anchor_by_dials: false,
                anchor_records_purchases: false,
            },
            trust: TrustConfig { evidence: true, wary: true },
            knowledge: KnowledgeConfig {
                paper_reading: vec!["crates/civitas/personas/paper-brief.md".to_string()],
                readme_headings: vec!["## The model".into(), "## Why it is Sybil-proof".into()],
                wallet_namespaces: [
                    "tour",
                    "onboarding",
                    "acceptance",
                    "bond",
                    "offers",
                    "contracts",
                    "myContracts",
                    "receivables",
                    "requests",
                    "governance",
                    "community",
                    "support",
                ]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            },
        }
    }
}

impl RunConfig {
    /// Everybody the founding deals a card to: the first day's town and those
    /// who come to it later.
    pub fn town_size(&self) -> usize {
        self.population as usize + self.arrivals.count as usize
    }

    pub fn load(path: &str) -> Result<RunConfig, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        let cfg: RunConfig = serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
        cfg.check()?;
        Ok(cfg)
    }

    /// Refuse a configuration that could not produce a run, before anything is
    /// written.
    /// **What a deck's supplier card asks of the town** (`Card::supplier`):
    /// somebody the ledger holds no account for at the founding to play it
    /// (`world::supplier_index`), and a supplier for every service the town
    /// draws (`SocialConfig::services_ppm`). Asked where the cards are read.
    pub fn check_supplier(&self, deck_has_supplier: bool) -> Result<(), String> {
        if deck_has_supplier {
            match self.adopters_at_genesis {
                Some(a) if (a as usize) < self.town_size() && a >= self.founders => {}
                _ => {
                    return Err(format!(
                        "{} holds a supplier card and the town has nobody outside the ledger at its founding to play                          it: set adopters_at_genesis below the town's size",
                        self.cards_path
                    ))
                }
            }
        }
        if self.social.services_ppm > 0 && !deck_has_supplier {
            return Err(format!(
                "social.services_ppm {} and {} holds no supplier card to supply them for cash",
                self.social.services_ppm, self.cards_path
            ));
        }
        Ok(())
    }

    pub fn check(&self) -> Result<(), String> {
        if self.format_version != FORMAT_VERSION {
            return Err(format!("config format_version {} is not {FORMAT_VERSION}", self.format_version));
        }
        if !self.cap_dollars.is_finite() || self.cap_dollars < 0.0 {
            return Err(format!("cap_dollars {} is not an amount", self.cap_dollars));
        }
        if self.cap_dollars > 0.0 && self.model.price.is_none() && self.model.backend != Backend::Scripted {
            return Err(
                "cap_dollars is set and model.price is not: a cap nobody can price is a cap nobody enforces".into()
            );
        }
        if let Some(p) = &self.model.price {
            p.binds(&self.model)?;
        }
        let openai = matches!(self.model.backend, Backend::OpenAi | Backend::OpenAiResponses);
        if openai && self.model.base_url.trim().is_empty() {
            return Err("model.base_url is empty: name the endpoint that speaks the dialect".into());
        }
        if self.model.backend != Backend::Scripted && self.model.model.trim().is_empty() {
            return Err("model.model is empty: name the one model every person is played by".into());
        }
        // What `extra_body` may NOT name: the fields a backend writes itself.
        // Merged last, they would win, and the run would quietly not be the
        // run its manifest describes — a model nothing records, a tool list
        // nobody wrote, a conversation replaced, or a stream this crate
        // cannot read and would pay a whole reply to fail on.
        let written_here: &[&str] = match self.model.backend {
            Backend::Anthropic => &["model", "messages", "tools", "tool_choice", "system", "max_tokens"],
            Backend::OpenAi => &["model", "messages", "tools", "tool_choice"],
            Backend::OpenAiResponses => {
                &["model", "instructions", "input", "tools", "tool_choice", "max_output_tokens", "store"]
            }
            Backend::Scripted => &[],
        };
        for key in self.model.extra_body.keys() {
            // Whatever the backend, this crate reads a whole answer and not a
            // stream of one: asked for a stream it would pay for the reply in
            // full and then fail to parse it, which no retry can mend.
            if key == "stream" && self.model.backend != Backend::Scripted {
                return Err("model.extra_body names \"stream\": this reads an answer whole, never as it arrives".into());
            }
            let its_own = self.model.backend == Backend::OpenAi && *key == self.model.max_tokens_field;
            if written_here.contains(&key.as_str()) || its_own {
                return Err(format!(
                    "model.extra_body names {key:?}, which this backend writes itself: merged last it would win, \
                     and the run would not be the one its manifest describes"
                ));
            }
        }
        if self.founders == 0 || self.founders > self.population {
            return Err(format!("{} founders in a population of {}", self.founders, self.population));
        }
        if let Some(adopters) = self.adopters_at_genesis {
            if adopters < self.founders || adopters > self.population {
                return Err(format!(
                    "{adopters} of {} people already use edet, which is fewer than its {} founders or more than the town",
                    self.population, self.founders
                ));
            }
        }
        if self.arrivals.count > 0 {
            if self.arrivals.every_ticks == 0 {
                return Err(format!("{} arrivals with no days between them", self.arrivals.count));
            }
            // An arrival is a person with no account; a town where everybody
            // has one from the first day has nobody to choose them from.
            if self.adopters_at_genesis.is_none() {
                return Err("arrivals in a town where everybody has an account from the first day".into());
            }
        }
        if self.founder_seed_minor == 0 {
            return Err("founder_seed_minor is zero: a community with no seed can do nothing".into());
        }
        if self.anchor && self.anchor_seed_pct <= 100 {
            return Err(format!(
                "anchor_seed_pct {} is not above a hundred: the anchor declares the largest seed",
                self.anchor_seed_pct
            ));
        }
        let s = &self.social;
        let shares = [
            ("trusted_ppm", s.trusted_ppm),
            ("acquaintance_ppm", s.acquaintance_ppm),
            ("anchor_ppm", s.anchor_ppm),
            ("buys_from_anchor_ppm", s.buys_from_anchor()),
            ("sells_to_anchor_ppm", s.sells_to_anchor()),
            ("services_ppm", s.services_ppm),
        ];
        for (name, ppm) in shares.into_iter().chain(s.credit_ppm.map(|c| ("credit_ppm", c))) {
            if ppm > 1_000_000 {
                return Err(format!("social.{name} {ppm} is more than everybody"));
            }
        }
        for (name, ppm) in [
            ("anchor_ppm", s.anchor_ppm),
            ("buys_from_anchor_ppm", s.buys_from_anchor()),
            ("sells_to_anchor_ppm", s.sells_to_anchor()),
            ("services_ppm", s.services_ppm),
        ] {
            if ppm > 0 && !self.anchor {
                return Err(format!("social.{name} {ppm} in a town with no anchor to trade with"));
            }
        }
        if !(0.0..=1.0).contains(&self.seal_amounts) {
            return Err(format!("seal_amounts {} is not in [0, 1]", self.seal_amounts));
        }
        if self.target_ticks == 0 {
            return Err("target_ticks is zero".into());
        }
        if !matches!(self.model.cache_ttl.as_str(), "5m" | "1h") {
            return Err(format!("model.cache_ttl {:?} is neither \"5m\" nor \"1h\"", self.model.cache_ttl));
        }
        let e = &self.economy;
        if e.jump_min_ppm > e.jump_max_ppm || e.cut_keeps_ppm > 1_000_000 {
            return Err("economy: a jump range is inverted or a cut keeps more than everything".into());
        }
        if e.bills_to_anchor_ppm > 1_000_000 {
            return Err(format!("economy.bills_to_anchor_ppm {} is more than the whole bill", e.bills_to_anchor_ppm));
        }
        if e.bills_to_anchor_ppm > 0 && !self.anchor {
            return Err(format!(
                "economy.bills_to_anchor_ppm {} in a town with no anchor to be its administration",
                e.bills_to_anchor_ppm
            ));
        }
        // A service nobody records is bought from the supplier by the
        // settlement at the day's end, and without it would be bought from
        // nobody.
        if self.social.services_ppm > 0 && !e.settle_unrecorded {
            return Err(format!(
                "social.services_ppm {} with economy.settle_unrecorded off: a service is bought in cash only where the \
                 town settles what nobody records",
                self.social.services_ppm
            ));
        }
        // Kinds share out the services a town draws, and none is drawn where
        // the town draws no service.
        let kinds = &self.social.service_kinds;
        if !kinds.is_empty() {
            if self.social.services_ppm == 0 {
                return Err("social.service_kinds with social.services_ppm 0: no service is drawn to be one".into());
            }
            let total: u64 = kinds.iter().map(|k| k.share_ppm).sum();
            if total != PPM {
                return Err(format!("social.service_kinds: the shares add up to {total}, not {PPM}"));
            }
            if let Some(k) = kinds
                .iter()
                .find(|k| k.name.trim().is_empty() || k.min_minor == 0 || k.min_minor > k.max_minor)
            {
                return Err(format!(
                    "social.service_kinds: {:?} needs a name and a band of at least 1 with its least no more than its most",
                    k.name
                ));
            }
            // A kind's trades are cards of the town's households, and a kind
            // of goods is supplied by homes that work with goods.
            for k in kinds {
                for t in &k.trades {
                    match self.households.get(t) {
                        None => {
                            return Err(format!(
                                "social.service_kinds: {:?} is supplied by {t:?}, which is no household of the town",
                                k.name
                            ));
                        }
                        Some(h) if k.goods && !h.goods => {
                            return Err(format!(
                                "social.service_kinds: {:?} is goods, and {t:?} does not work with goods",
                                k.name
                            ));
                        }
                        Some(_) => {}
                    }
                }
            }
        }
        // A bill on a home's note is paid by the settlement at the day's end,
        // and without it would never be paid at all.
        if e.bills_to_anchor_ppm > 0 && !e.settle_unrecorded {
            return Err(format!(
                "economy.bills_to_anchor_ppm {} with economy.settle_unrecorded off: a bill on a home's note is paid \
                 when its day ends only where the town settles what nobody records",
                e.bills_to_anchor_ppm
            ));
        }
        // A card's goods and employer, and a kind's goods, are facts of the
        // town's goods and hours, and say nothing where it has none.
        match e.stock {
            None => {
                if !e.restocks_from.is_empty() {
                    return Err(
                        "economy.restocks_from, and economy.stock is absent: the town has no goods to restock".into()
                    );
                }
                if let Some((name, _)) = self.households.iter().find(|(_, h)| h.goods || h.employed) {
                    return Err(format!(
                        "household {name:?} works with goods or for an employer, and economy.stock is absent: the \
                         town has no goods and no hours for it to"
                    ));
                }
                if let Some(k) = kinds.iter().find(|k| k.goods) {
                    return Err(format!(
                        "social.service_kinds: {:?} is goods, and economy.stock is absent: the town has no goods",
                        k.name
                    ));
                }
            }
            Some(stock) => {
                if stock.goods_ppm == 0 || stock.goods_ppm >= PPM {
                    return Err(format!(
                        "economy.stock.goods_ppm {} is no share of a sale between nothing and the whole of it: at the \
                         whole, going without goods would cost a home nothing",
                        stock.goods_ppm
                    ));
                }
                if let Some(m) = stock.anchor_margin_ppm.filter(|&m| m == 0 || m >= PPM) {
                    return Err(format!(
                        "economy.stock.anchor_margin_ppm {m} is no margin between nothing and what the cooperative \
                         paid: leave it out to sell at what it paid"
                    ));
                }
                // A sale is supplied where it is settled, and the
                // cooperative buys what it sells by recording it.
                if !self.notify_same_day {
                    return Err(
                        "economy.stock with notify_same_day off: the cooperative signs what its members' work sold \
                         it in a session after theirs, which is the notification round's"
                            .into(),
                    );
                }
                if !e.settle_unrecorded || !self.social.anchor_records_purchases {
                    return Err(
                        "economy.stock with economy.settle_unrecorded or social.anchor_records_purchases off: what a \
                         seller supplies is settled where the town settles the day's trades, and the cooperative \
                         holds only what it records buying"
                            .into(),
                    );
                }
                self.check_restocks(stock)?;
            }
        }
        for (name, h) in &self.households {
            if h.buys_ppm.is_some_and(|b| b > 1_000_000) {
                return Err(format!("household {name:?}: buys_ppm {:?} is more than every day", h.buys_ppm));
            }
            if !matches!(h.income_period, None | Some(7) | Some(14) | Some(30)) {
                return Err(format!("household {name:?}: income_period {:?} is none of 7, 14 or 30", h.income_period));
            }
            if h.income_pct == 0 && h.bills_pct > 0 {
                return Err(format!("household {name:?}: no income at all against bills that fall due"));
            }
        }
        Ok(())
    }

    /// **A town that restocks names, for every card that works with goods, the
    /// trades it restocks from, each of which works with goods**
    /// (`Stock::restock_below_ppm`, `EconomyConfig::restocks_from`): a card
    /// left out would never restock, and a restock is goods. A table without
    /// the dial restocks nobody.
    fn check_restocks(&self, stock: economy::Stock) -> Result<(), String> {
        let table = &self.economy.restocks_from;
        let Some(below) = stock.restock_below_ppm else {
            return match table.is_empty() {
                true => Ok(()),
                false => Err("economy.restocks_from with no economy.stock.restock_below_ppm: nobody restocks".into()),
            };
        };
        if below == 0 || below >= PPM {
            return Err(format!(
                "economy.stock.restock_below_ppm {below} is no share of the opening goods between nothing and all of them"
            ));
        }
        let goods = |name: &str| self.households.get(name).is_some_and(|h| h.goods);
        if let Some(card) = table.keys().find(|c| !goods(c)) {
            return Err(format!("economy.restocks_from: {card:?} is no household that works with goods"));
        }
        for (card, trades) in table {
            if trades.is_empty() {
                return Err(format!("economy.restocks_from: {card:?} restocks from no trade"));
            }
            if let Some(t) = trades.iter().find(|t| !goods(t)) {
                return Err(format!(
                    "economy.restocks_from: {card:?} restocks from {t:?}, which does not work with goods"
                ));
            }
        }
        if let Some((card, _)) = self.households.iter().find(|(c, h)| h.goods && !table.contains_key(*c)) {
            return Err(format!(
                "household {card:?} works with goods, and economy.restocks_from names no trade it restocks from"
            ));
        }
        Ok(())
    }

    pub fn path(&self, rel: &str) -> std::path::PathBuf {
        std::path::Path::new(&self.repo).join(rel)
    }

    pub fn tier_of(&self, card_name: &str) -> Tier {
        self.tiers.get(card_name).copied().unwrap_or(self.default_tier)
    }

    /// What this card's household is like. A card this table does not name
    /// lives at the town's own base, on the rhythm its draw gives it.
    pub fn household_of(&self, card_name: &str) -> Household {
        self.households.get(card_name).copied().unwrap_or_default()
    }

    /// Whether this card's person has a day on every tick
    /// (`CardSessions::every_tick`).
    pub fn every_tick(&self, card_name: &str) -> bool {
        self.sessions_by_card.get(card_name).is_some_and(|s| s.every_tick)
    }

    /// The calls a session of this card's person may make
    /// (`CardSessions::max_calls_per_turn`, else `model.max_calls_per_turn`).
    pub fn max_calls_of(&self, card_name: &str) -> u32 {
        self.sessions_by_card
            .get(card_name)
            .and_then(|s| s.max_calls_per_turn)
            .unwrap_or(self.model.max_calls_per_turn)
    }

    /// What this card's model calls add to the request body
    /// (`CardSessions::extra_body`), if anything.
    pub fn extra_body_of(&self, card_name: &str) -> Option<&serde_json::Map<String, serde_json::Value>> {
        self.sessions_by_card
            .get(card_name)
            .map(|s| &s.extra_body)
            .filter(|m| !m.is_empty())
    }

    /// Whether this card's person gives a reason with every signature and
    /// decline (`CardSessions::reasons`).
    pub fn reasons_of(&self, card_name: &str) -> bool {
        self.sessions_by_card.get(card_name).is_some_and(|s| s.reasons)
    }
}
