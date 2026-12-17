//! The OpenAI backends, chat-completions and Responses, and the conversion between their shapes and the
//! Anthropic block shape the tape holds.

use serde_json::{json, Value};

use crate::event::Usage;

use super::patience::{
    rough_of, says_it_loosely, says_too_long, still_weather, too_long_already, with_patience, Answered,
};
use super::{governor, merge_all, CallError, Governor, Model, Request, Response};

/// Which of OpenAI's two dialects a call is made in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Dialect {
    /// `POST /chat/completions`, which every compatible server speaks.
    Chat,
    /// `POST /responses`, which OpenAI's own endpoint speaks.
    Responses,
}

/// A model on this machine, over an OpenAI-compatible chat-completions
/// endpoint, or a hosted one in either of OpenAI's dialects.
pub struct OpenAi {
    client: reqwest::blocking::Client,
    dialect: Dialect,
    url: String,
    key: Option<String>,
    model: String,
    /// What the endpoint calls the reply's token bound.
    tokens_field: String,
    retries: u32,
    extra: serde_json::Map<String, Value>,
    patience: std::time::Duration,
    /// What the model can hold, in tokens; zero for "no bound of ours".
    context_tokens: u64,
    calls: u64,
    governor: Option<&'static Governor>,
}

impl OpenAi {
    pub fn new(cfg: &crate::config::ModelConfig) -> Result<OpenAi, String> {
        let key = match cfg.api_key_env.trim() {
            "" => None,
            var => Some(std::env::var(var).map_err(|_| format!("model.api_key_env names {var}, which is not set"))?),
        };
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(cfg.timeout_secs))
            .build()
            .map_err(|e| e.to_string())?;
        let (dialect, path) = match cfg.backend {
            crate::config::Backend::OpenAiResponses => (Dialect::Responses, "responses"),
            _ => (Dialect::Chat, "chat/completions"),
        };
        Ok(OpenAi {
            client,
            dialect,
            url: format!("{}/{path}", cfg.base_url.trim_end_matches('/')),
            key,
            model: cfg.model.clone(),
            retries: cfg.retries,
            extra: cfg.extra_body.clone(),
            patience: std::time::Duration::from_secs(cfg.timeout_secs),
            tokens_field: match cfg.max_tokens_field.trim() {
                "" => "max_tokens".to_string(),
                named => named.to_string(),
            },
            context_tokens: cfg.context_tokens,
            calls: 0,
            governor: governor(cfg.tokens_per_minute),
        })
    }
}

/// The words of a turn, its text blocks joined; whatever else the turn holds is
/// read apart.
fn text_of(blocks: &[Value]) -> String {
    blocks
        .iter()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// A turn's blocks, whether the tape holds them as a list or as one string.
fn blocks_of(m: &Value) -> Vec<Value> {
    match &m["content"] {
        Value::Array(a) => a.clone(),
        Value::String(s) => vec![json!({ "type": "text", "text": s })],
        _ => Vec::new(),
    }
}

/// What a tool returned, as both dialects take it: a string.
fn result_text(b: &Value) -> String {
    match &b["content"] {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// The conversation as the chat-completions dialect takes it: a system message,
/// then user and assistant turns, with a tool call on the assistant's side and
/// a `tool` message per result.
fn to_openai(req: &Request) -> Vec<Value> {
    let mut out = vec![json!({ "role": "system", "content": text_of(req.system) })];
    for m in req.messages {
        let blocks = blocks_of(m);
        let role = m["role"].as_str().unwrap_or("user");
        // A tool result is its own message, and it must follow the call it
        // answers, so results are emitted before the text of the same turn.
        for b in blocks.iter().filter(|b| b["type"] == "tool_result") {
            out.push(json!({
                "role": "tool",
                "tool_call_id": b["tool_use_id"],
                "content": result_text(b),
            }));
        }
        let calls: Vec<Value> = blocks
            .iter()
            .filter(|b| b["type"] == "tool_use")
            .map(|b| {
                json!({
                    "id": b["id"],
                    "type": "function",
                    "function": { "name": b["name"], "arguments": b["input"].to_string() },
                })
            })
            .collect();
        let said = text_of(&blocks);
        if !calls.is_empty() {
            let mut msg = json!({ "role": "assistant", "tool_calls": calls });
            if !said.is_empty() {
                msg["content"] = json!(said);
            }
            out.push(msg);
        } else if !said.is_empty() {
            out.push(json!({ "role": role, "content": said }));
        }
    }
    out
}

/// The tools as the dialect declares them.
fn to_openai_tools(tools: &[Value]) -> Vec<Value> {
    tools
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t["name"],
                    "description": t["description"],
                    "parameters": t["input_schema"],
                },
            })
        })
        .collect()
}

/// A reply, back in the block shape the tape keeps.
fn from_openai(message: &Value, id: u64) -> Vec<Value> {
    let mut content = Vec::new();
    if let Some(text) = message["content"].as_str().filter(|t| !t.trim().is_empty()) {
        content.push(json!({ "type": "text", "text": text }));
    }
    for (n, call) in message["tool_calls"].as_array().into_iter().flatten().enumerate() {
        let raw = call["function"]["arguments"].clone();
        // The dialect passes arguments as a string of JSON; some servers pass
        // the object itself. Both are read, and neither is guessed at.
        let input = match &raw {
            Value::String(s) => serde_json::from_str(s).unwrap_or(json!({})),
            Value::Object(_) => raw.clone(),
            _ => json!({}),
        };
        let call_id = call["id"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("call_{id}_{n}"));
        content.push(json!({
            "type": "tool_use",
            "id": call_id,
            "name": call["function"]["name"],
            "input": input,
        }));
    }
    content
}

/// The conversation as the Responses dialect takes it: a list of ITEMS, where a
/// tool call and its result are items of their own beside the turns' words. A
/// call is sent without the item id the endpoint gave it, since nothing is
/// stored there (`store: false`) and an id would name a reasoning item this
/// tape never kept.
pub(super) fn to_responses(req: &Request) -> Vec<Value> {
    let mut out = Vec::new();
    for m in req.messages {
        let blocks = blocks_of(m);
        let role = m["role"].as_str().unwrap_or("user");
        // A result must follow the call it answers, so a turn's results go
        // before its words, as in the other dialect.
        for b in blocks.iter().filter(|b| b["type"] == "tool_result") {
            out.push(json!({
                "type": "function_call_output",
                "call_id": b["tool_use_id"],
                "output": result_text(b),
            }));
        }
        let said = text_of(&blocks);
        if !said.is_empty() {
            out.push(json!({ "role": role, "content": said }));
        }
        for b in blocks.iter().filter(|b| b["type"] == "tool_use") {
            out.push(json!({
                "type": "function_call",
                "call_id": b["id"],
                "name": b["name"],
                "arguments": b["input"].to_string(),
            }));
        }
    }
    out
}

/// The tools as the Responses dialect declares them: flat, and NOT strict. The
/// dialect makes a function strict unless told otherwise, and a strict schema
/// must close every object and require every property, which these do not.
pub(super) fn to_responses_tools(tools: &[Value]) -> Vec<Value> {
    tools
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "name": t["name"],
                "description": t["description"],
                "parameters": t["input_schema"],
                "strict": false,
            })
        })
        .collect()
}

/// A reply in the Responses dialect, back in the block shape the tape keeps,
/// with the stop reason the session reads. Reasoning items are no part of
/// it: the other dialect never returned them, and the conversation holds what
/// was said and done (`reasoning_of` reads their summary for the tape). **A reply cut at its token bound says `max_tokens`**, as the session
/// asks, since the bound here counts the reasoning too and a model that
/// thought past it leaves nothing else.
pub(super) fn from_responses(v: &Value) -> (Vec<Value>, String) {
    let mut content = Vec::new();
    let mut called = false;
    for item in v["output"].as_array().into_iter().flatten() {
        match item["type"].as_str() {
            Some("message") => {
                let text = item["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|p| p["type"] == "output_text")
                    .filter_map(|p| p["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                if !text.trim().is_empty() {
                    content.push(json!({ "type": "text", "text": text }));
                }
            }
            Some("function_call") => {
                called = true;
                let input = match &item["arguments"] {
                    Value::String(s) => serde_json::from_str(s).unwrap_or(json!({})),
                    Value::Object(_) => item["arguments"].clone(),
                    _ => json!({}),
                };
                content.push(json!({
                    "type": "tool_use",
                    "id": item["call_id"],
                    "name": item["name"],
                    "input": input,
                }));
            }
            _ => {}
        }
    }
    let stop = if v["status"] == "incomplete" && v["incomplete_details"]["reason"] == "max_output_tokens" {
        "max_tokens"
    } else if called {
        "tool_use"
    } else {
        "end_turn"
    };
    (content, stop.to_string())
}

/// **A call in the Responses dialect**: the conversation as items, the tools
/// flat, nothing stored at the endpoint, the configuration's additions and
/// the call's own over them (`merge_all`), and the reasoning's summary asked
/// for where the run has its model reason (`ask_for_summary`).
pub(super) fn responses_body(model: &str, req: &Request, extra: &serde_json::Map<String, Value>) -> Value {
    let mut body = json!({
        "model": model,
        "instructions": text_of(req.system),
        "input": to_responses(req),
        "tools": to_responses_tools(req.tools),
        "max_output_tokens": req.max_tokens,
        "store": false,
        "stream": false,
    });
    if let Some(choice) = &req.tool_choice {
        body["tool_choice"] = json!({ "type": "function", "name": choice["name"] });
    }
    merge_all(&mut body, extra, req);
    ask_for_summary(&mut body);
    body
}

/// **A run that has its model reason asks for the summary of it**
/// (`reasoning.summary`), unless its configuration names a summary of its
/// own: the endpoint writes it beside the reasoning it bills as output, and
/// the tape keeps it as why a person acted (`tape::Exchange::reasoning`). A
/// run that names no reasoning asks for none.
pub(super) fn ask_for_summary(body: &mut Value) {
    if let Some(r) = body.get_mut("reasoning").and_then(Value::as_object_mut) {
        r.entry("summary").or_insert_with(|| json!("auto"));
    }
}

/// **The model's summary of its reasoning**, from the reasoning items of a
/// reply in the Responses dialect: their summary texts, in order, or `None`
/// where there are none.
pub(super) fn reasoning_of(v: &Value) -> Option<String> {
    let parts: Vec<&str> = v["output"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["type"] == "reasoning")
        .flat_map(|item| item["summary"].as_array().into_iter().flatten())
        .filter(|p| p["type"] == "summary_text")
        .filter_map(|p| p["text"].as_str())
        .filter(|t| !t.trim().is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

impl OpenAi {
    /// One call, tried again while what refused it is weather. A local server
    /// says 503 while it loads a model and 429 when its queue is full, and
    /// both are answered by waiting rather than by losing a person's day.
    fn ask(&self, body: &Value) -> Result<Answered, CallError> {
        let send = |_: u32| {
            let mut request = self.client.post(&self.url).header("content-type", "application/json");
            if let Some(key) = &self.key {
                request = request.header("authorization", format!("Bearer {key}"));
            }
            request.json(body).send()
        };
        with_patience(self.retries, self.patience, send)
    }
}

impl Model for OpenAi {
    fn call(&mut self, req: &Request) -> Result<Response, CallError> {
        self.calls += 1;
        let mut body = match self.dialect {
            Dialect::Chat => {
                let mut body = json!({
                    "model": self.model,
                    "messages": to_openai(req),
                    "tools": to_openai_tools(req.tools),
                    "stream": false,
                });
                body[&self.tokens_field] = json!(req.max_tokens);
                if let Some(choice) = &req.tool_choice {
                    // The dialect names a forced tool the other way round.
                    body["tool_choice"] = json!({ "type": "function", "function": { "name": choice["name"] } });
                }
                body
            }
            Dialect::Responses => responses_body(&self.model, req, &self.extra),
        };
        if self.dialect == Dialect::Chat {
            merge_all(&mut body, &self.extra, req);
        }
        if let Some(full) = too_long_already(&body, req.max_tokens, self.context_tokens) {
            return Err(full);
        }
        // The limiter counts the prompt and the reply it may write; so does
        // the estimate the call goes out under.
        let ticket = self.governor.map(|g| g.admit(rough_of(&body) + u64::from(req.max_tokens)));
        let Answered { status, text, waited_out } = self.ask(&body)?;
        let v: Value = serde_json::from_str(&text)
            .map_err(|_| CallError::Failed(format!("{status}: {}", text.chars().take(300).collect::<String>())))?;
        if !status.is_success() {
            let message = v["error"]["message"].as_str().unwrap_or(&text).to_string();
            // One rule for both: what the loop refuses to retry as a life too
            // long is what retires the person, and nothing else does.
            // Weather clears; a refusal that outlasted every wait does not.
            if says_too_long(status.as_u16(), &message)
                || (waited_out && status.as_u16() == 500 && says_it_loosely(&message))
            {
                return Err(CallError::ContextFull(message));
            }
            if let Some(weather) = still_weather(status, waited_out, &message) {
                return Err(weather);
            }
            return Err(CallError::Failed(format!("{status}: {message}")));
        }
        if self.dialect == Dialect::Responses {
            return self.read_response(&v, ticket);
        }
        if let (Some(g), Some(t)) = (self.governor, ticket) {
            let n = |k: &str| v["usage"][k].as_u64().unwrap_or(0);
            g.settle(t, n("prompt_tokens") + n("completion_tokens"));
        }
        let choice = &v["choices"][0];
        let content = from_openai(&choice["message"], self.calls);
        if content.is_empty() {
            return Err(CallError::Failed("the reply held neither words nor a tool call".into()));
        }
        let n = |k: &str| v["usage"][k].as_u64().unwrap_or(0);
        // This dialect reports a cache hit inside the prompt's own count —
        // `prompt_tokens` is the whole prompt and `cached_tokens` the part of
        // it that was already there — where the other dialect reports the two
        // apart. Counted as they come, a cached token would be billed at the
        // fresh rate, and the cache that a run's whole price rests on would be
        // invisible in the one figure that measures it.
        let cached = v["usage"]["prompt_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0);
        Ok(Response {
            content,
            stop_reason: choice["finish_reason"].as_str().unwrap_or("").to_string(),
            usage: Usage::call(n("prompt_tokens").saturating_sub(cached), n("completion_tokens"), cached, 0),
            reasoning: None,
        })
    }

    fn name(&self) -> String {
        format!("openai/{}", self.model)
    }
}

impl OpenAi {
    /// A successful answer in the Responses dialect. Its usage reports a cache
    /// hit inside the input's count, as chat-completions does, under other
    /// names; its output count includes the reasoning, which is billed as
    /// output.
    fn read_response(&self, v: &Value, ticket: Option<u64>) -> Result<Response, CallError> {
        let n = |k: &str| v["usage"][k].as_u64().unwrap_or(0);
        if let (Some(g), Some(t)) = (self.governor, ticket) {
            g.settle(t, n("input_tokens") + n("output_tokens"));
        }
        let (content, stop_reason) = from_responses(v);
        // A reply that thought past its bound is the session's to name; any
        // other empty reply is a failure, as in the other dialect.
        if content.is_empty() && stop_reason != "max_tokens" {
            return Err(CallError::Failed("the reply held neither words nor a tool call".into()));
        }
        let cached = v["usage"]["input_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0);
        Ok(Response {
            content,
            stop_reason,
            usage: Usage::call(n("input_tokens").saturating_sub(cached), n("output_tokens"), cached, 0),
            reasoning: reasoning_of(v),
        })
    }
}
