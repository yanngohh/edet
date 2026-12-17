//! The Anthropic Messages API backend.

use serde_json::{json, Value};

use crate::event::Usage;

use super::patience::{
    rough_of, says_it_loosely, says_too_long, still_weather, too_long_already, with_patience, Answered,
};
use super::{governor, merge_all, CallError, Governor, Model, Request, Response};

pub struct Anthropic {
    client: reqwest::blocking::Client,
    key: String,
    model: String,
    retries: u32,
    extra: serde_json::Map<String, Value>,
    /// What the model can hold, counted before the call is made. Zero is no
    /// bound of ours; a number is the one check that does not depend on the
    /// endpoint's English.
    context_tokens: u64,
    /// How long a call may spend WAITING to be tried again, over all its
    /// attempts: one timeout's worth, so a call is bounded by about two.
    patience: std::time::Duration,
    governor: Option<&'static Governor>,
}

impl Anthropic {
    pub fn new(
        model: &str,
        timeout_secs: u64,
        key_file: Option<&str>,
        retries: u32,
        context_tokens: u64,
        extra: serde_json::Map<String, Value>,
        tokens_per_minute: u64,
    ) -> Result<Anthropic, String> {
        let key = match key_file {
            Some(path) => std::fs::read_to_string(path)
                .map_err(|e| format!("{path}: {e}"))?
                .trim()
                .to_string(),
            None => std::env::var("ANTHROPIC_API_KEY")
                .map_err(|_| "no credential: set ANTHROPIC_API_KEY or pass --api-key-file".to_string())?,
        };
        if key.is_empty() {
            return Err("the credential is empty".into());
        }
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(timeout_secs))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Anthropic {
            client,
            key,
            model: model.to_string(),
            retries,
            extra,
            context_tokens,
            patience: std::time::Duration::from_secs(timeout_secs),
            governor: governor(tokens_per_minute),
        })
    }
}

impl Anthropic {
    /// One call, tried again while what refused it is weather: a rate limit,
    /// an overloaded endpoint, a gateway, a request that never came back. The
    /// wait is what the endpoint asked for, or a doubling.
    fn ask(&self, body: &Value) -> Result<Answered, CallError> {
        let send = |_: u32| {
            self.client
                .post("https://api.anthropic.com/v1/messages")
                .header("x-api-key", &self.key)
                .header("anthropic-version", "2023-06-01")
                .header("content-type", "application/json")
                .json(body)
                .send()
        };
        with_patience(self.retries, self.patience, send)
    }
}

impl Model for Anthropic {
    fn call(&mut self, req: &Request) -> Result<Response, CallError> {
        let mut body = json!({
            "model": self.model,
            "max_tokens": req.max_tokens,
            "system": req.system,
            "messages": req.messages,
            "tools": req.tools,
        });
        if let Some(choice) = &req.tool_choice {
            body["tool_choice"] = choice.clone();
        }
        merge_all(&mut body, &self.extra, req);
        if let Some(full) = too_long_already(&body, req.max_tokens, self.context_tokens) {
            return Err(full);
        }
        let ticket = self.governor.map(|g| g.admit(rough_of(&body) + u64::from(req.max_tokens)));
        let Answered { status, text, waited_out } = self.ask(&body)?;
        let v: Value = serde_json::from_str(&text)
            .map_err(|_| CallError::Failed(format!("{status}: {}", text.chars().take(300).collect::<String>())))?;
        if !status.is_success() {
            let message = v["error"]["message"].as_str().unwrap_or("").to_string();
            let kind = v["error"]["type"].as_str().unwrap_or("").to_string();
            // The same rule the loop reads, and the same one the local
            // backend reads: a life too long is what retires a person, and it
            // is decided in one place.
            // Weather clears; a refusal that outlasted every wait does not.
            if says_too_long(status.as_u16(), &message)
                || (waited_out && status.as_u16() == 500 && says_it_loosely(&message))
            {
                return Err(CallError::ContextFull(message));
            }
            if let Some(weather) = still_weather(status, waited_out, &message) {
                return Err(weather);
            }
            return Err(CallError::Failed(format!("{status} {kind}: {message}")));
        }
        let u = &v["usage"];
        let n = |k: &str| u[k].as_u64().unwrap_or(0);
        if let (Some(g), Some(t)) = (self.governor, ticket) {
            g.settle(
                t,
                n("input_tokens")
                    + n("cache_read_input_tokens")
                    + n("cache_creation_input_tokens")
                    + n("output_tokens"),
            );
        }
        Ok(Response {
            content: v["content"].as_array().cloned().unwrap_or_default(),
            stop_reason: v["stop_reason"].as_str().unwrap_or("").to_string(),
            usage: Usage::call(
                n("input_tokens"),
                n("output_tokens"),
                n("cache_read_input_tokens"),
                n("cache_creation_input_tokens"),
            ),
            reasoning: None,
        })
    }

    fn name(&self) -> String {
        format!("anthropic/{}", self.model)
    }
}
