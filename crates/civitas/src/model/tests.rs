//! Tests of the model backends.

use serde_json::json;

use super::openai::{ask_for_summary, from_responses, reasoning_of, responses_body, to_responses, to_responses_tools};
use super::patience::{backoff, still_weather, worth_waiting};

use super::*;

#[test]
fn a_refusal_s_own_words_name_the_wait() {
    let openai = "Rate limit reached for gpt-5.6-luna in organization org-x on tokens per min (TPM): Limit 500000, \
                  Used 498917, Requested 89972. Please try again in 10.666s. Visit https://platform.openai.com/account/rate-limits to learn more.";
    assert_eq!(asked_in_body(openai), Some(11));
    assert_eq!(asked_in_body("Please try again in 859ms."), Some(1));
    assert_eq!(asked_in_body("Please try again in 37ms."), Some(1));
    assert_eq!(asked_in_body("Please try again in 2m."), Some(120));
    assert_eq!(asked_in_body("overloaded"), None);
    assert_eq!(asked_in_body("try again in soon"), None);
}

#[test]
fn the_wait_is_what_was_asked_and_capped_at_a_minute() {
    assert!(backoff(0, Some(11)) >= std::time::Duration::from_secs(11));
    assert!(backoff(0, Some(11)) < std::time::Duration::from_millis(11_500));
    assert!(backoff(9, Some(600)) <= std::time::Duration::from_millis(60_500));
    assert!(backoff(3, None) >= std::time::Duration::from_secs(8));
}

#[test]
fn the_governor_admits_up_to_its_limit_and_settles_to_what_was_counted() {
    let g = Governor {
        limit: 100,
        window: std::sync::Mutex::new(std::collections::VecDeque::new()),
        next: std::sync::atomic::AtomicU64::new(0),
    };
    let a = g.admit(60);
    let b = g.admit(30);
    assert_eq!(g.in_flight(), 90);
    g.settle(a, 50);
    assert_eq!(g.in_flight(), 80);
    // Room for twenty more goes at once; the settled figure is what counts.
    let started = std::time::Instant::now();
    g.admit(20);
    assert!(started.elapsed() < Governor::MINUTE, "it went at once: a call with no room waits the minute out");
    assert_eq!(g.in_flight(), 100);
    g.settle(b, 0);
    assert_eq!(g.in_flight(), 70);
    // A ticket already gone is nothing to correct.
    g.settle(999, 5);
    assert_eq!(g.in_flight(), 70);
}

#[test]
fn a_call_bigger_than_the_limit_goes_when_the_window_is_empty() {
    let g = Governor {
        limit: 10,
        window: std::sync::Mutex::new(std::collections::VecDeque::new()),
        next: std::sync::atomic::AtomicU64::new(0),
    };
    let started = std::time::Instant::now();
    g.admit(50);
    assert!(started.elapsed() < Governor::MINUTE, "it went at once: a call with no room waits the minute out");
    assert_eq!(g.in_flight(), 50);
}

#[test]
fn weather_that_outlasted_the_patience_is_named_as_weather() {
    let s = |n: u16| reqwest::StatusCode::from_u16(n).unwrap();
    assert!(matches!(still_weather(s(429), true, "limit"), Some(CallError::Weather(_))));
    assert!(matches!(still_weather(s(503), true, "busy"), Some(CallError::Weather(_))));
    assert!(still_weather(s(429), false, "limit").is_none());
    assert!(still_weather(s(401), true, "no key").is_none());
    // A CDN's gateway codes are waited out like a gateway's.
    for code in 520..=524 {
        assert!(worth_waiting(code, &format!("error code: {code}")), "{code}");
        assert!(matches!(still_weather(s(code), true, "error code"), Some(CallError::Weather(_))));
    }
    assert!(!worth_waiting(525, "SSL handshake failed"));
}

#[test]
fn the_responses_dialect_sends_each_call_before_its_result() {
    let system = [json!({ "type": "text", "text": "You live here." })];
    let messages = [
        json!({ "role": "user", "content": [{ "type": "text", "text": "Day 1.", "cache_control": { "type": "ephemeral" } }] }),
        json!({ "role": "assistant", "content": [
            { "type": "text", "text": "Let me look." },
            { "type": "tool_use", "id": "call_a", "name": "offers", "input": { "all": true } },
        ] }),
        json!({ "role": "user", "content": [
            { "type": "tool_result", "tool_use_id": "call_a", "content": "nothing waits" },
        ] }),
        json!({ "role": "assistant", "content": "Done." }),
    ];
    let tools = [json!({ "name": "offers", "description": "d", "input_schema": { "type": "object" } })];
    let req =
        Request { system: &system, messages: &messages, tools: &tools, max_tokens: 10, tool_choice: None, extra: None };
    let items = to_responses(&req);
    assert_eq!(
        items,
        vec![
            json!({ "role": "user", "content": "Day 1." }),
            json!({ "role": "assistant", "content": "Let me look." }),
            json!({ "type": "function_call", "call_id": "call_a", "name": "offers", "arguments": "{\"all\":true}" }),
            json!({ "type": "function_call_output", "call_id": "call_a", "output": "nothing waits" }),
            json!({ "role": "assistant", "content": "Done." }),
        ]
    );
    let declared = to_responses_tools(&tools);
    assert_eq!(declared[0]["name"], "offers");
    assert_eq!(declared[0]["parameters"], json!({ "type": "object" }));
    assert_eq!(declared[0]["strict"], false);
}

#[test]
fn a_responses_reply_comes_back_as_blocks_without_its_reasoning() {
    let reply = json!({
        "status": "completed",
        "output": [
            { "type": "reasoning", "id": "rs_1", "summary": [] },
            { "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "I'll sign." }] },
            { "type": "function_call", "id": "fc_1", "call_id": "call_b", "name": "sign", "arguments": "{\"offer\":3}" },
        ],
    });
    let (content, stop) = from_responses(&reply);
    assert_eq!(
        content,
        vec![
            json!({ "type": "text", "text": "I'll sign." }),
            json!({ "type": "tool_use", "id": "call_b", "name": "sign", "input": { "offer": 3 } }),
        ]
    );
    assert_eq!(stop, "tool_use");
    let words = json!({ "status": "completed", "output": [
        { "type": "message", "content": [{ "type": "output_text", "text": "Nothing today." }] },
    ] });
    assert_eq!(from_responses(&words).1, "end_turn");
    // A model that reasoned past its bound leaves nothing else, and the
    // session is told the bound was reached.
    let cut = json!({
        "status": "incomplete",
        "incomplete_details": { "reason": "max_output_tokens" },
        "output": [{ "type": "reasoning", "id": "rs_2", "summary": [] }],
    });
    assert_eq!(from_responses(&cut), (Vec::new(), "max_tokens".to_string()));
}

/// **A run that has its model reason asks for the summary of it, and the
/// summary is kept apart from the reply** (`ask_for_summary`,
/// `reasoning_of`): never a block of the conversation, its parts in order,
/// and nothing where the endpoint wrote none. A summary the configuration
/// names is kept, and a run that asks for no reasoning asks for no summary.
///
/// Mutations that bite: let `from_responses` read the summary as words;
/// write `summary` over a configured one; ask for one with no reasoning;
/// leave `ask_for_summary` out of `responses_body`.
#[test]
fn a_reasoning_summary_is_asked_for_and_kept_out_of_the_reply() {
    let reply = json!({
        "status": "completed",
        "output": [
            { "type": "reasoning", "id": "rs_1", "summary": [
                { "type": "summary_text", "text": "**Weighing it**\n\nSigning pays my default." },
                { "type": "summary_text", "text": "I'll sign." },
            ] },
            { "type": "function_call", "id": "fc_1", "call_id": "call_s", "name": "sign_offer", "arguments": "{}" },
        ],
    });
    let (content, _) = from_responses(&reply);
    assert_eq!(content, vec![json!({ "type": "tool_use", "id": "call_s", "name": "sign_offer", "input": {} })]);
    assert_eq!(reasoning_of(&reply).as_deref(), Some("**Weighing it**\n\nSigning pays my default.\n\nI'll sign."));
    let silent = json!({ "output": [{ "type": "reasoning", "id": "rs_2", "summary": [] }] });
    assert_eq!(reasoning_of(&silent), None);

    let mut body = json!({ "reasoning": { "effort": "medium" } });
    ask_for_summary(&mut body);
    assert_eq!(body["reasoning"], json!({ "effort": "medium", "summary": "auto" }));
    let mut own = json!({ "reasoning": { "effort": "low", "summary": "detailed" } });
    ask_for_summary(&mut own);
    assert_eq!(own["reasoning"]["summary"], "detailed");
    let mut none = json!({ "model": "m" });
    ask_for_summary(&mut none);
    assert_eq!(none, json!({ "model": "m" }));

    // The body a call sends: the town's effort, and the summary beside it.
    let town = json!({ "reasoning": { "effort": "medium" }, "service_tier": "default" });
    let (system, messages, tools) = (Vec::new(), Vec::new(), Vec::new());
    let req =
        Request { system: &system, messages: &messages, tools: &tools, max_tokens: 10, tool_choice: None, extra: None };
    let body = responses_body("m", &req, town.as_object().expect("an object"));
    assert_eq!(body["reasoning"], json!({ "effort": "medium", "summary": "auto" }));
    assert_eq!((body["store"].as_bool(), body["service_tier"].as_str()), (Some(false), Some("default")));
}

/// **A call's own additions are written over the configuration's**
/// (`merge_all`, `CardSessions::extra_body`): a card's reasoning effort
/// replaces the town's, and what the card does not name stays the town's.
/// The two answers to an offer ask a reason only where the card says so
/// (`tools::with_reasons`).
///
/// Mutations that bite: drop the call's merge from `merge_all`; merge the
/// call's before the configuration's; add `why` to every tool.
#[test]
fn a_card_s_own_body_is_written_over_the_town_s_and_its_answers_ask_a_reason() {
    let town = json!({ "reasoning": { "effort": "medium" }, "service_tier": "default" });
    let town = town.as_object().expect("an object").clone();
    let own = json!({ "reasoning": { "effort": "high" } });
    let own = own.as_object().expect("an object").clone();
    let (system, messages, tools) = (Vec::new(), Vec::new(), Vec::new());
    let mut req =
        Request { system: &system, messages: &messages, tools: &tools, max_tokens: 10, tool_choice: None, extra: None };
    let mut body = json!({ "model": "m" });
    merge_all(&mut body, &town, &req);
    assert_eq!(body["reasoning"]["effort"], "medium");
    req.extra = Some(&own);
    let mut body = json!({ "model": "m" });
    merge_all(&mut body, &town, &req);
    assert_eq!((body["reasoning"]["effort"].as_str(), body["service_tier"].as_str()), (Some("high"), Some("default")));

    let plain = crate::tools::definitions(true);
    let asked = crate::tools::with_reasons(plain.clone());
    for (p, a) in plain.iter().zip(&asked) {
        let answers = matches!(p["name"].as_str(), Some("sign_offer" | "decline_offer"));
        let required = a["input_schema"]["required"].as_array().expect("required");
        assert_eq!(required.contains(&json!("why")), answers, "{}", p["name"]);
        assert_eq!(a["input_schema"]["properties"].get("why").is_some(), answers, "{}", p["name"]);
        assert!(p["input_schema"]["properties"].get("why").is_none(), "{}", p["name"]);
    }
}
