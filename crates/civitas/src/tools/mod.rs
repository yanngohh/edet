//! **The tools a person's wallet gives them**, in the shape an MCP server
//! declares tools: a name, a description, a JSON input schema.
//!
//! Reads answer from the world as it stands, through the node's own
//! disclosure rules with the person as the viewer, so what a person sees of
//! anybody else is what a member sees over a node. Acts are tried at once on a
//! copy of the world that carries the day's earlier acts, answer with what they
//! came to, and are kept to be applied when the day ends. **No tool takes an
//! acting member**: the dispatcher is bound to one person, and every act is
//! theirs.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use edet_state::types::MemberId;

use crate::acts::{Act, ActResult};
use crate::world::World;

mod acts;
mod cover;
mod reads;

pub use cover::{
    booked, cover_line, guarantee_reach, in_kind_owed, nets_entirely, pays_first, preview, risk_seen, split,
    stood_reach, Booked, Split,
};

/// What `offer_sale` does, wherever the town is.
const OFFER_SALE: &str = "Offer a sale on the ledger, as seller or buyer. The buyer pays from the balance they hold, then as far as the community covers them, and owes the seller the rest as an IOU due in the days you name. The seller is paid at once for all but the IOU, and what anybody receives pays their own debts due soonest first. It waits for the other person to sign. Name a member by number, or anybody in town by address: a neighbour with no account yet is seated by this first trade, which is bonded against your own standing. \"new\" brings in a stranger the town has not met: somebody your note names, you name by their address.";

/// What `repay` does, wherever the town is.
const REPAY: &str = "Offer to pay off what you owe somebody in kind, an IOU or a carried piece, by selling to them: something you deliver, which they take in place of what you owe. The ledger takes the amount off what you owe them in kind, the one due soonest first, whichever contract you name; it books nothing new and costs no bond. It cannot be more than you owe them in kind in all, and a part that leaves a contract open must be at least a 128th of what that contract was for. They must sign. It never reaches a debt to the community, nor a defaulted piece while its holder still owes the community its share of that default: negative debt you are paid on edet pays those, and a sale paid in cash does not.";

/// **Where the town settles a day's trades, a repayment in kind is the
/// day's sale to the creditor** (`Day::act`, `World::recorded_by`).
const REPAY_SETTLES: &str = "What you deliver is today's sale to them, the one your note brings you: you can \
     repay only on a day you sell to them, for no more than that sale, and what of it you do not repay is paid in cash \
     when your day ends, as a sale nobody records is. A sale to them that their own note carries is theirs to record.";

/// **Where the town settles a day's trades, a sale on edet is a trade of the
/// day** (`Day::act`, `World::recorded_by`).
const SALE_SETTLES: &str = "What you offer is a trade your note brings you today, with that person and on your \
     side of it, for no more than your offers today have left of it: what you leave off edet of it is settled when \
     your day ends, as a trade nobody records is. Your bill from the town administration is offered for exactly \
     what it comes to. A sale that brings in a \"new\" stranger is the one your note need not bring.";

const PAY_CASH: &str =
    "Pay somebody in cash, outside the ledger, which does not see it: it pays nothing you owe there.";

const PAY_CASH_SETTLES: &str = "Pay somebody in cash, outside the ledger, which does not see it: it pays nothing you owe there. The trades your note brings you are not paid this way: unless one is recorded on edet, the town pays it in cash when your day ends, the buyer to the seller, your sales before your purchases; recorded, and every offer of it declined that day, it pays it in cash when the day is over.";

/// **The two answers to an offer, asking a reason** (`CardSessions::reasons`):
/// `sign_offer` and `decline_offer` take a `why` the person must fill, which
/// the act ignores and the tape keeps with it.
pub fn with_reasons(mut tools: Vec<Value>) -> Vec<Value> {
    for tool in tools.iter_mut() {
        if matches!(tool["name"].as_str(), Some("sign_offer" | "decline_offer")) {
            let schema = &mut tool["input_schema"];
            schema["properties"]["why"] = json!({ "type": "string", "description": "Why, in a sentence." });
            if let Some(required) = schema["required"].as_array_mut() {
                required.push(json!("why"));
            }
        }
    }
    tools
}

/// The tools a person is handed. `settles` says the town pays a day's
/// trades in cash by itself (`EconomyConfig::settle_unrecorded`), which the
/// cash tool must not contradict.
pub fn definitions(settles: bool) -> Vec<Value> {
    let t = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({
            "name": name,
            "description": description,
            "input_schema": { "type": "object", "properties": properties, "required": required },
        })
    };
    let s = |d: &str| json!({ "type": "string", "description": d });
    let i = |d: &str| json!({ "type": "integer", "description": d });
    let sale = match settles {
        true => format!("{OFFER_SALE} {SALE_SETTLES}"),
        false => OFFER_SALE.to_string(),
    };
    let repay = match settles {
        true => format!("{REPAY} {REPAY_SETTLES}"),
        false => REPAY.to_string(),
    };
    vec![
        t("my_account", "Your own account as the ledger shows it to you — your balance, when each part of it is gone, and what you owe — your cash, and the standing instructions you have left.", json!({}), &[]),
        t("members", "The community's members, fifty at a time, as the ledger shows them to you, with the risk figure your wallet computes for each.", json!({ "after": i("Show members after this member number.") }), &[]),
        t("neighbours", "The people you know: the ones you have dealt with or grew up around, and whether each of them uses edet at all.", json!({}), &[]),
        t("member", "One member in detail, as the ledger shows them to you.", json!({ "member": i("The member number.") }), &["member"]),
        t("contract", "One contract, as the ledger shows it to you.", json!({ "contract": i("The contract number.") }), &["contract"]),
        t("offers", "Offers waiting for your signature, and offers of yours waiting for somebody else's.", json!({}), &[]),
        t("rules", "The community's governed parameters and the bonds its writes reserve.", json!({}), &[]),
        t("proposals", "Every governance proposal and who has assented.", json!({}), &[]),
        t("economy", "Your cash and bills, and the published figures on prices and incomes.", json!({}), &[]),
        t("square", "The most recent posts on the public square.", json!({}), &[]),
        t("mail", "Your private messages, sent and received.", json!({}), &[]),
        t("offer_sale", &sale,
          json!({ "counterparty": s("A member number, an address, or \"new\"."), "you_are": s("\"seller\" or \"buyer\"."), "amount": s("The amount."), "days": i(&format!("Days until it falls due: at least {}, at most {}.", edet_kernel::constants::MIN_MATURITY_EPOCHS, edet_kernel::constants::MAX_HORIZON_EPOCHS)) }),
          &["counterparty", "you_are", "amount", "days"]),
        t("repay", &repay,
          json!({ "contract": i("A contract you owe them on in kind: it names whom you are repaying."), "amount": s("The amount.") }),
          &["contract", "amount"]),
        t("extend_contract", "Offer to move a contract's due day. Both parties must sign.", json!({ "contract": i("The contract number."), "new_due_day": i("The new due day.") }), &["contract", "new_due_day"]),
        t("sign_offer", "Sign an offer waiting for you.", json!({ "ref": s("The offer's reference, as the offers list shows it.") }), &["ref"]),
        t("decline_offer", "Decline an offer waiting for you, or withdraw one of yours.", json!({ "ref": s("The offer's reference.") }), &["ref"]),
        t("declare_seed", "As a seed member, lower the seed you stand behind. It can never be raised this way.", json!({ "seed": s("The new, lower seed.") }), &["seed"]),
        t("propose", "Put a governance proposal to the community.",
          json!({ "kind": s("\"param_change\", \"redenominate\", \"suspend\", \"unsuspend\" or \"seed_amendment\"."),
                  "key": s("For a param_change: RiskK, SealAmounts, BondFraction, StakeDecay, SeedRate, CoverHorizon, FadeTerms, SeatFraction, StakeFraction, PassLife or CoverWindow."),
                  "value": s("For a param_change: the new value."),
                  "num": i("For a redenomination: the numerator."), "den": i("For a redenomination: the denominator."),
                  "member": i("For a suspension: the member."), "amount": s("For a seed amendment: the seed you commit.") }),
          &["kind"]),
        t("assent", "Assent to a governance proposal.", json!({ "proposal": i("The proposal number.") }), &["proposal"]),
        t("support", "List the members a share of what your sales bring in pays down, with weights: it pays what they owe and never more.", json!({ "beneficiaries": { "type": "array", "items": { "type": "object", "properties": { "member": { "type": "integer" }, "weight": { "type": "number" } }, "required": ["member", "weight"] } } }), &["beneficiaries"]),
        t("register_guardians", "Name the members who may together recover your account.", json!({ "guardians": { "type": "array", "items": { "type": "integer" } }, "threshold": i("How many of them must agree.") }), &["guardians", "threshold"]),
        t("leave_ledger", "Leave the ledger for good, in two calls: the first asks to leave, and the second leaves once the wait the ledger names has run. Leaving cannot be undone.", json!({}), &[]),
        t("pay_cash", if settles { PAY_CASH_SETTLES } else { PAY_CASH }, json!({ "to": s("A member number or an address."), "amount": s("The amount."), "note": s("What it is for.") }), &["to", "amount"]),
        t("post", "Say something on the public square, where everybody can read it.", json!({ "text": s("What you say.") }), &["text"]),
        t("message", "Send a private message.", json!({ "to": s("A member number or an address."), "text": s("What you say.") }), &["to", "text"]),
        t("diary", "Write in your own diary: who you are becoming, and why. Nobody else reads it.", json!({ "text": s("The entry.") }), &["text"]),
        t("set_instruction", "Leave a standing instruction your wallet carries out while you are away: sign the purchases one member offers to make from you, as long as all they owe you at your own risk, this purchase with it, stays within an amount. Giving the same member a higher amount raises it. A repayment to you is never signed for you.",
          json!({ "kind": s("\"accept_from\"."), "member": i("The member."), "max_amount": s("The most they may owe you in all for a purchase of theirs to be signed.") }),
          &["kind"]),
        t("revoke_instruction", "Remove a standing instruction.", json!({ "id": i("The instruction's number.") }), &["id"]),
        t("end_day", "You are done for today.", json!({}), &[]),
    ]
}

/// The tools that read. Every other tool but `end_day` is an act.
pub const READS: &[&str] = &[
    "my_account",
    "members",
    "member",
    "neighbours",
    "contract",
    "offers",
    "rules",
    "proposals",
    "economy",
    "square",
    "mail",
];

/// How many acts a day's exchange says were kept: tool calls that are acts,
/// answered without error, before the day ended. The tape's event for that day
/// must record exactly this many — the check that the two layers of a tape
/// describe the same day.
pub fn kept_in(messages: &[Value]) -> usize {
    let mut names = std::collections::BTreeMap::new();
    let mut kept = 0;
    for m in messages {
        for b in m["content"].as_array().into_iter().flatten() {
            match b["type"].as_str() {
                Some("tool_use") => {
                    names.insert(b["id"].to_string(), b["name"].as_str().unwrap_or_default().to_string());
                }
                Some("tool_result") => {
                    let name = names.get(&b["tool_use_id"].to_string()).cloned().unwrap_or_default();
                    let over = b["content"].as_str() == Some(DAY_OVER);
                    let act = !READS.contains(&name.as_str()) && name != "end_day";
                    if act && !over && b["is_error"] != true {
                        kept += 1;
                    }
                }
                _ => {}
            }
        }
    }
    kept
}

/// What every tool call after the day ended is answered with.
pub const DAY_OVER: &str = "Your day is over.";

/// A day's dispatcher: bound to one person, reading the world, trying acts on
/// its copy.
pub struct Day<'a> {
    pub world: &'a World,
    /// The wallet's English for a refusal, by code, to put beside the code a
    /// refusal answers with. A member's wallet says this much on the screen
    /// that refused them.
    pub errors: &'a BTreeMap<String, String>,
    pub scratch: World,
    pub person: usize,
    pub tick: u64,
    pub acts: Vec<Act>,
    /// Acts the check refused, kept for the tape and never applied.
    pub refused: Vec<(Act, ActResult)>,
    pub ended: bool,
    tried: u64,
}

pub struct Answer {
    pub text: String,
    pub is_error: bool,
}

/// A view, as a person's wallet would answer them. Written COMPACT: pretty
/// printing this tree is 62% whitespace measured over a scripted run's 1,200
/// answers, and every character of it is carried for the rest of that person's
/// life.
fn ok(v: Value) -> Answer {
    Answer { text: serde_json::to_string(&readable(v)).unwrap_or_default(), is_error: false }
}

/// A party as a wallet puts it on the screen: an address, or a member by
/// number. The ledger's own encoding of a key is thirty-two numbers, which is
/// sixteen per cent of everything a person is told, measured over a scripted
/// run, and no wallet has ever shown one.
fn readable(v: Value) -> Value {
    match v {
        Value::Object(map) => {
            // A party and nothing else: the ledger writes a key as thirty-two
            // bytes and a member as a whole number, and anything shaped
            // otherwise is left exactly as it came.
            if map.len() == 1 {
                if let Some(Value::Array(bytes)) = map.get("Key") {
                    let raw: Vec<u8> = bytes
                        .iter()
                        .filter_map(|b| b.as_u64().filter(|n| *n < 256).map(|n| n as u8))
                        .collect();
                    if let (true, Ok(key)) = (raw.len() == bytes.len(), <[u8; 32]>::try_from(raw.as_slice())) {
                        let address = edet_view::disclose::key_address_bytes(crate::world::CHAIN_ID, &key);
                        return json!(edet_view::disclose::address_hex(&address));
                    }
                }
                if let Some(Value::Number(n)) = map.get("Member") {
                    if n.is_u64() {
                        return json!(format!("member {n}"));
                    }
                }
            }
            Value::Object(map.into_iter().map(|(k, x)| (k, readable(x))).collect())
        }
        Value::Array(xs) => Value::Array(xs.into_iter().map(readable).collect()),
        other => other,
    }
}

fn no(reason: impl Into<String>) -> Answer {
    Answer { text: reason.into(), is_error: true }
}

impl<'a> Day<'a> {
    pub fn new(world: &'a World, errors: &'a BTreeMap<String, String>, person: usize, tick: u64) -> Self {
        Day {
            world,
            errors,
            scratch: world.clone(),
            person,
            tick,
            acts: Vec::new(),
            refused: Vec::new(),
            ended: false,
            tried: 0,
        }
    }

    fn me(&self) -> Option<MemberId> {
        self.world.persons[self.person].member
    }

    pub fn call(&mut self, name: &str, input: &Value) -> Answer {
        let r = match name {
            "my_account" => self.my_account(),
            "members" => self.members(input),
            "member" => self.member(input),
            "neighbours" => self.neighbours(),
            "contract" => self.contract(input),
            "offers" => self.offers(),
            "rules" => Ok(ok(edet_view::disclose::params(self.world.st()))),
            "proposals" => Ok(ok(edet_view::disclose::proposals(self.world.st()))),
            "economy" => self.economy(),
            "square" => self.square(),
            "mail" => self.mail(),
            "end_day" => {
                self.ended = true;
                Ok(Answer { text: DAY_OVER.into(), is_error: false })
            }
            _ => self.act(name, input),
        };
        match r {
            Ok(a) => a,
            Err(reason) => no(reason),
        }
    }
}
