//! The scripted model: a person who calls nothing and plays a deterministic day.

use serde_json::{json, Value};

use crate::event::Usage;

use super::{CallError, Model, Request, Response};

/// A fixed policy over the same tools, for exercising the apparatus. It keeps
/// nothing between calls: what it does next is read off the conversation it is
/// handed, which is what makes a scripted tape the same tape whether it was
/// lived in one sitting or five.
pub struct Scripted;

fn tool_use(id: u64, name: &str, input: Value) -> Response {
    Response {
        content: vec![
            json!({ "type": "tool_use", "id": format!("toolu_scripted_{id}"), "name": name, "input": input }),
        ],
        stop_reason: "tool_use".into(),
        usage: Usage { calls: 1, ..Default::default() },
        reasoning: None,
    }
}

fn digest_of(s: &str) -> u64 {
    let d = edet_state::root::value_digest(s.as_bytes());
    u64::from_be_bytes(d[..8].try_into().expect("eight bytes"))
}

impl Model for Scripted {
    fn call(&mut self, req: &Request) -> Result<Response, CallError> {
        // Where the call sits in the conversation, not how many this PROCESS
        // has made: a run of sixty days in one sitting and the same run in
        // three wrote tapes differing in nothing but these ids, and a tape
        // that depends on when somebody stopped for lunch is not the tape of
        // the run. A day's messages only grow, so no two calls of a day share
        // one.
        let id = req.messages.len() as u64;
        if let Some(choice) = &req.tool_choice {
            if choice["name"] == "write_card" {
                return Ok(tool_use(
                    id,
                    "write_card",
                    json!({
                        "name": "neighbour",
                        "card": "You fix bicycles from a shed behind your house. Most of your customers pay when they collect, and a few pay when they can.",
                        "tier": "wallet",
                    }),
                ));
            }
        }
        // Where in the day this is: a note opens it, the offers come back
        // next, and whatever follows the one act it takes ends it.
        let last = req.messages.last().cloned().unwrap_or(Value::Null);
        let blocks = last["content"].as_array().cloned().unwrap_or_default();
        let opens = blocks
            .iter()
            .any(|b| b["type"] == "text" && b["text"].as_str().is_some_and(|t| t.starts_with("Day ")));
        let previous = req
            .messages
            .iter()
            .rev()
            .nth(1)
            .and_then(|m| m["content"].as_array())
            .and_then(|c| c.iter().find_map(|b| b["name"].as_str().map(str::to_string)));
        let who = digest_of(&req.system.last().map(|v| v.to_string()).unwrap_or_default());
        if opens {
            return Ok(tool_use(id, "offers", json!({})));
        }
        let result = blocks.iter().find_map(|b| b["content"].as_str().map(str::to_string));
        if previous.as_deref() == Some("my_account") {
            let account: Value = result
                .as_deref()
                .and_then(|r| serde_json::from_str(r).ok())
                .unwrap_or(Value::Null);
            // A debt it owes is repaid in full, by a sale to its creditor.
            let owed = account["account"]["owes"].as_array().and_then(|o| {
                o.iter().find_map(|c| {
                    let open = matches!(c["status"].as_str(), Some("active" | "expired"));
                    let left = c["outstanding"].as_f64().filter(|x| *x > 0.0)?;
                    open.then_some((c["id"].as_u64()?, left))
                })
            });
            if let Some((c, left)) = owed {
                return Ok(tool_use(id, "repay", json!({ "contract": c, "amount": format!("{left:.2}") })));
            }
        }
        if previous.as_deref() != Some("offers") {
            return Ok(tool_use(id, "end_day", json!({})));
        }
        let offers: Value = result
            .as_deref()
            .and_then(|r| serde_json::from_str(r).ok())
            .unwrap_or(Value::Null);
        if let Some(r) = offers["awaiting_me"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(|e| e["ref"].as_str())
        {
            return Ok(tool_use(id, "sign_offer", json!({ "ref": r })));
        }
        Ok(match digest_of(&format!("{who}/{}", req.messages.len())) % 6 {
            0 => tool_use(
                id,
                "offer_sale",
                json!({ "counterparty": "new", "you_are": "seller", "amount": "20.00", "days": 30 }),
            ),
            1 => tool_use(
                id,
                "offer_sale",
                json!({ "counterparty": (who % 8).to_string(), "you_are": "seller", "amount": "15.00", "days": 30 }),
            ),
            2 => tool_use(id, "post", json!({ "text": "Good morning, everybody." })),
            3 => tool_use(
                id,
                "set_instruction",
                json!({ "kind": "accept_from", "member": (who % 8), "max_amount": "25.00" }),
            ),
            4 => tool_use(id, "my_account", json!({})),
            _ => tool_use(id, "diary", json!({ "text": "An ordinary day." })),
        })
    }

    fn name(&self) -> String {
        "scripted".into()
    }
}
