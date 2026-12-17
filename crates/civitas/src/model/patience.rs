//! How a call to a model waits: which refusals are worth waiting out, how long to back off, and the retry loop
//! the backends share.

use serde_json::Value;

use super::{asked_in_body, CallError};

/// What a wait might fix, and what it cannot.
///
/// A rate limit, an overloaded endpoint or a gateway between here and it is
/// weather and is waited out. A key that is wrong, a body that is malformed
/// or a life too long for the model is an answer, and is returned at once —
/// a life too long even where a local server reports it as a 500, which is
/// why the BODY is read before this is asked.
pub(super) fn worth_waiting(status: u16, body: &str) -> bool {
    come_back_later(status) && !says_too_long(status, body)
}

/// The statuses that mean come back later rather than do not come back.
///
/// 520 to 524 are the gateway in front of a hosted endpoint saying what 502
/// and 504 say — the origin answered nothing it could read, refused the
/// connection, or took too long — in a CDN's own numbers. Read as an answer,
/// a bare "error code: 520" costs a person their day; waited out, a minute.
fn come_back_later(status: u16) -> bool {
    matches!(status, 408 | 409 | 425 | 429 | 500 | 502 | 503 | 504 | 520..=524 | 529)
}

/// Whether what came back says the life was too long for the model.
///
/// Two lists, because the two ways of saying it are not equally sure.
///
/// **What names the model's own context** is believed whatever the status,
/// since a local server reports a life it cannot hold as a 500 as readily as
/// a 400. **The looser way of saying it** — too long, too large, too many
/// tokens — is the vocabulary of gateways as much as of models: a 414 is a
/// URI too long, a 413 is a payload too large, a 504's page says the upstream
/// took too long. It is believed only where the status already says the
/// REQUEST was refused, and never where it says come back later, or a person
/// who was merely rate-limited is retired for somebody else's sentence.
///
/// Neither list holds the bare word `context`: a proxy's "context deadline
/// exceeded" is a timeout and an "invalid security context" is a key.
pub(super) fn says_too_long(status: u16, body: &str) -> bool {
    const NAMES_THE_CONTEXT: [&str; 12] = [
        "context length",
        "context window",
        "context size",
        "context limit",
        "context overflow",
        "context is full",
        "context exhaust",
        "ran out of context",
        "exceeds the context",
        "exceed the context",
        "maximum context",
        "available context",
    ];
    let low = body.to_ascii_lowercase();
    if NAMES_THE_CONTEXT.iter().any(|phrase| low.contains(phrase)) {
        return true;
    }
    !come_back_later(status) && says_it_loosely(body)
}

/// The vocabulary a gateway shares with a model: a 414 is a URI too long, a
/// 413 a payload too large. Believed where the request was refused outright,
/// or where waiting it out changed nothing.
pub(super) fn says_it_loosely(body: &str) -> bool {
    const SAYS_IT_LOOSELY: [&str; 3] = ["too long", "too large", "too many tokens"];
    let low = body.to_ascii_lowercase();
    SAYS_IT_LOOSELY.iter().any(|phrase| low.contains(phrase))
}

/// How long to wait before trying again: what the endpoint asked for, capped
/// at a minute because a wait longer than that is a decision for a person, or
/// else a doubling from one second. Either way it is spread, because the case
/// this exists for is many workers refused at the same instant by one shared
/// limit — and told, all of them, to come back at the same instant.
pub(super) fn backoff(attempt: u32, asked: Option<u64>) -> std::time::Duration {
    let base = match asked {
        Some(secs) => secs.min(60) * 1000,
        None => (1u64 << attempt.min(5)) * 1000,
    };
    std::time::Duration::from_millis(base + spread())
}

/// Up to half a second of difference between two workers, taken from the
/// clock and the thread, since two threads refused in the same millisecond
/// would otherwise wait exactly as long as each other.
pub(super) fn spread() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    std::thread::current().id().hash(&mut h);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::from(d.subsec_nanos()))
        .unwrap_or(0);
    (h.finish() ^ now) % 500
}

/// The seconds an endpoint asked to be left alone for. A date rather than a
/// count of seconds — which the standard allows and neither endpoint here
/// sends — reads as no answer at all, and the doubling stands in for it.
fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let secs = headers.get("retry-after")?.to_str().ok()?.trim().parse::<f64>().ok()?;
    (secs.is_finite() && secs > 0.0).then(|| secs.ceil() as u64)
}

/// What an endpoint answered, and whether the answer outlasted every wait.
///
/// **Weather clears.** A 500 still standing after all the patience there was
/// is the server's own error and not a moment's trouble, so a body that says
/// a life is too long — in the loose words a gateway also uses — is believed
/// at that point and nowhere earlier: a local server reporting an overflow
/// that way is answered by retiring the person rather than by asking it again
/// tomorrow and every day after.
///
/// It is 500 and not every retryable status, because 429, 502, 503 and 504
/// say WHO is refusing: a limit, a gateway, an endpoint that is loading. Only
/// the first of them is the model's own server answering about this request,
/// and only it should be able to end a person on a loose sentence.
pub(super) struct Answered {
    pub(super) status: reqwest::StatusCode,
    pub(super) text: String,
    pub(super) waited_out: bool,
}

/// One call, tried again while what refused it is weather and there is
/// patience left.
///
/// **A timeout is not weather.** The same body given to the same endpoint
/// takes the same time to generate, so resending it spends `timeout_secs`
/// again for the same answer; it is returned as the failure it is, and the
/// person's day is a silence. What is retried is a refusal that arrived
/// QUICKLY — a limit, an overload, a gateway — or a connection that never
/// opened.
///
/// **Patience is in seconds, not in tries**, because tries alone bound
/// nothing: five attempts at a ten-minute timeout is fifty minutes for one
/// call, and a day of twenty-four calls is a day of wall clock. No wait is
/// begun that would take the call past its patience.
pub(super) fn with_patience(
    retries: u32,
    patience: std::time::Duration,
    send: impl Fn(u32) -> reqwest::Result<reqwest::blocking::Response>,
) -> Result<Answered, CallError> {
    let start = std::time::Instant::now();
    let mut attempt = 0u32;
    loop {
        match send(attempt) {
            Ok(resp) => {
                let status = resp.status();
                let asked = retry_after(resp.headers());
                let text = match resp.text() {
                    Ok(text) => text,
                    // A body that stopped arriving is the same weather as a
                    // connection that dropped, and is waited out the same way.
                    Err(e) => {
                        let wait = backoff(attempt, asked);
                        if e.is_timeout() || attempt >= retries || start.elapsed() + wait >= patience {
                            return Err(CallError::Failed(format!("the response could not be read: {e}")));
                        }
                        attempt += 1;
                        std::thread::sleep(wait);
                        continue;
                    }
                };
                if status.is_success() || !worth_waiting(status.as_u16(), &text) {
                    return Ok(Answered { status, text, waited_out: false });
                }
                if attempt >= retries {
                    return Ok(Answered { status, text, waited_out: true });
                }
                let wait = backoff(attempt, asked.or_else(|| asked_in_body(&text)));
                if start.elapsed() + wait >= patience {
                    return Ok(Answered { status, text, waited_out: true });
                }
                attempt += 1;
                std::thread::sleep(wait);
            }
            Err(e) => {
                let wait = backoff(attempt, None);
                if e.is_timeout() || attempt >= retries || start.elapsed() + wait >= patience {
                    return Err(CallError::Failed(format!("the request did not complete: {e}")));
                }
                attempt += 1;
                std::thread::sleep(wait);
            }
        }
    }
}

/// A refusal that outlasted the patience, as the two backends both read it:
/// weather that did not clear is the endpoint's failure and not the person's,
/// and the run may live the day again later.
pub(super) fn still_weather(status: reqwest::StatusCode, waited_out: bool, message: &str) -> Option<CallError> {
    (waited_out && come_back_later(status.as_u16())).then(|| CallError::Weather(format!("{status}: {message}")))
}

/// Four characters to the token, which is the rule of thumb a local endpoint's
/// own tokeniser is not worth a round trip to improve on.
/// A life counted before it is sent, against what the model can hold: the
/// check that needs no wording from anybody. Zero asks nothing.
///
/// What is counted is what is POSTED — the local backend sends a body of a
/// different shape from the one it was handed — plus the room the reply is
/// promised, since a window holds the question and the answer together.
pub(super) fn too_long_already(sending: &Value, max_tokens: u32, context_tokens: u64) -> Option<CallError> {
    let rough = rough_of(sending) + u64::from(max_tokens);
    (context_tokens > 0 && rough > context_tokens)
        .then(|| CallError::ContextFull(format!("about {rough} tokens against a context of {context_tokens}")))
}

/// Four characters a token, over what is actually on the wire.
pub(super) fn rough_of(sending: &Value) -> u64 {
    (sending.to_string().len() / 4) as u64
}
