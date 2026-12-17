//! **The model a person is played by.**
//!
//! [`Anthropic`] speaks the Messages API: `POST /v1/messages` with the
//! `anthropic-version` header, tools declared as `name` / `description` /
//! `input_schema`, `tool_use` blocks back and `tool_result` blocks in the next
//! user message, and `cache_control` breakpoints so a person's growing life is
//! read from the prompt cache rather than again at full price. The credential
//! is `ANTHROPIC_API_KEY`, or a file named on the command line.
//!
//! [`OpenAi`] speaks the OpenAI chat-completions dialect: a model on this
//! machine — Ollama, llama.cpp's server, vLLM — so a run can be played for
//! nothing per day, or a hosted model that speaks the same dialect, which is
//! how a run reaches anything that is not the Anthropic API. The conversation is kept in
//! the Anthropic block shape the tape holds, whatever plays the run, and this
//! backend converts at the moment it calls and back again, so the player, the
//! report and the queue read one format. It speaks OpenAI's Responses dialect
//! too (`openai_responses`), the one in which a reasoning model may think and
//! call tools in the same reply; its reasoning is never sent back, and only
//! the summary of it the endpoint writes is kept, on the tape beside the
//! conversation and never in it.
//!
//! [`Scripted`] calls nothing. It looks at its own offers, signs what waits for
//! it, now and then offers a sale to somebody new or to another member, says
//! something on the square, and ends its day: enough to drive every path the
//! world has without spending anything. Its tape is not a run.

use serde_json::Value;

use crate::event::Usage;

mod anthropic;
mod openai;
mod patience;
mod scripted;
#[cfg(test)]
mod tests;

pub use anthropic::Anthropic;
pub use openai::OpenAi;
pub use scripted::Scripted;

use patience::spread;

pub struct Request<'a> {
    pub system: &'a [Value],
    pub messages: &'a [Value],
    pub tools: &'a [Value],
    pub max_tokens: u32,
    pub tool_choice: Option<Value>,
    /// What this call adds to the body over the configuration's own
    /// (`CardSessions::extra_body`), written after it so it wins.
    pub extra: Option<&'a serde_json::Map<String, Value>>,
}

pub struct Response {
    pub content: Vec<Value>,
    pub stop_reason: String,
    pub usage: Usage,
    /// The model's summary of its own reasoning, where the endpoint returns
    /// one; never part of the conversation (`tape::Exchange::reasoning`).
    pub reasoning: Option<String>,
}

#[derive(Debug)]
pub enum CallError {
    /// The conversation no longer fits the model's context.
    ContextFull(String),
    /// A refusal that a wait would have fixed and every wait there was did
    /// not: a limit, an overload, a gateway, still standing when the patience
    /// ran out. The day is lost to the endpoint and not to the person, and
    /// the run may try it again later in the tick.
    Weather(String),
    Failed(String),
}

/// **The tokens a minute this process has agreed to send**, shared by every
/// worker. A call asks for room before it goes, and waits here — where the
/// wait costs a minute — rather than being refused there, where it costs a
/// person their day.
///
/// A sliding minute of what was sent, each entry the estimate the call went
/// out under and then, once the endpoint has counted it, what it counted. A
/// call that is refused is still in the window under its estimate: the
/// endpoint's limiter did not count it, but the next call has no way to know
/// whether this one went through, and erring on the full side is what keeps
/// the window under the limit.
pub struct Governor {
    limit: u64,
    window: std::sync::Mutex<std::collections::VecDeque<(std::time::Instant, u64, u64)>>,
    next: std::sync::atomic::AtomicU64,
}

static GOVERNOR: std::sync::OnceLock<Governor> = std::sync::OnceLock::new();

/// The process's one governor, at this limit; `None` for no limit. The first
/// caller's limit stands, which is one run's one configuration.
pub fn governor(tokens_per_minute: u64) -> Option<&'static Governor> {
    (tokens_per_minute > 0).then(|| {
        GOVERNOR.get_or_init(|| Governor {
            limit: tokens_per_minute,
            window: std::sync::Mutex::new(std::collections::VecDeque::new()),
            next: std::sync::atomic::AtomicU64::new(0),
        })
    })
}

impl Governor {
    const MINUTE: std::time::Duration = std::time::Duration::from_secs(60);

    /// Room for `tokens`, waited for. Returns the ticket `settle` takes.
    pub fn admit(&self, tokens: u64) -> u64 {
        let id = self.next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        loop {
            let wait = {
                let mut w = self.window.lock().expect("the governor's lock");
                let now = std::time::Instant::now();
                while w.front().is_some_and(|(at, _, _)| now.duration_since(*at) >= Self::MINUTE) {
                    w.pop_front();
                }
                let used: u64 = w.iter().map(|(_, _, n)| n).sum();
                // A call bigger than the whole limit goes when the window is
                // empty, or it would never go at all.
                if used + tokens <= self.limit || w.is_empty() {
                    w.push_back((now, id, tokens));
                    return id;
                }
                let (oldest, _, _) = w.front().expect("a non-empty window has a front");
                Self::MINUTE.saturating_sub(now.duration_since(*oldest)) + std::time::Duration::from_millis(spread())
            };
            std::thread::sleep(wait);
        }
    }

    /// What the endpoint counted for a ticket, replacing the estimate it went
    /// out under. An entry already out of the window is nothing to correct.
    pub fn settle(&self, ticket: u64, counted: u64) {
        let mut w = self.window.lock().expect("the governor's lock");
        if let Some(entry) = w.iter_mut().find(|(_, id, _)| *id == ticket) {
            entry.2 = counted;
        }
    }

    /// What the window holds now, for a test and a log line.
    pub fn in_flight(&self) -> u64 {
        let w = self.window.lock().expect("the governor's lock");
        w.iter().map(|(_, _, n)| n).sum()
    }
}

/// **The seconds a refusal's own words ask for**, where the header said
/// nothing. OpenAI's `429` says "Please try again in 10.666s" — or "859ms" —
/// in the body and sends no `retry-after` for a token limit, so without this a
/// doubling from one second stood in for a wait the endpoint had named.
pub fn asked_in_body(text: &str) -> Option<u64> {
    let low = text.to_ascii_lowercase();
    let at = low.find("try again in ")? + "try again in ".len();
    let rest = &low[at..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let n: f64 = digits.parse().ok()?;
    let unit = rest[digits.len()..].trim_start();
    let secs = if unit.starts_with("ms") {
        n / 1000.0
    } else if unit.starts_with('s') {
        n
    } else if unit.starts_with('m') {
        n * 60.0
    } else {
        return None;
    };
    (secs.is_finite() && secs >= 0.0).then(|| (secs.ceil() as u64).max(1))
}

pub trait Model {
    fn call(&mut self, req: &Request) -> Result<Response, CallError>;
    /// The backend and model, as the manifest records them.
    fn name(&self) -> String;
}

/// What the configuration adds to a body, written last so it wins.
///
/// A field this crate does not model is the endpoint's business — a slower
/// half-price tier, a switch for a model that reasons before it answers — and
/// naming it in the configuration keeps it in the manifest, where a later
/// reader can see which run they are holding.
fn merge(body: &mut Value, extra: &serde_json::Map<String, Value>) {
    if let Some(map) = body.as_object_mut() {
        for (k, v) in extra {
            map.insert(k.clone(), v.clone());
        }
    }
}

/// The configuration's additions, then the call's own over them
/// (`Request::extra`, `CardSessions::extra_body`): a card's reasoning effort
/// in place of the town's, its service tier left as the town's.
pub(crate) fn merge_all(body: &mut Value, extra: &serde_json::Map<String, Value>, req: &Request) {
    merge(body, extra);
    if let Some(own) = req.extra {
        merge(body, own);
    }
}
