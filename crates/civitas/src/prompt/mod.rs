//! **What a person is told.**
//!
//! Who they are (their card, in the register `scripts/persona.py` writes
//! persons in), the town they live in, how their wallet works, and what they
//! know about the mechanism — which follows their tier: the paper, the
//! project's own account of the model, or only what the wallet itself explains.
//! Nothing a person is told names a run, a tick, a seed, an agent or a
//! simulation.
//!
//! Each day opens with a note of what happened to them since the last one:
//! money in and out, offers and what became of them, words addressed to them,
//! the square, and the published figures.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::config::{RunConfig, Tier};

mod day_note;
mod dealings;
#[cfg(test)]
mod tests;

pub use day_note::{
    day_note, debts_due, founding_facts, notified_note, price_pct, seats_left, CARRIED_FOR_YOU, CARRIED_OVER,
    DEBTS_PAID_BY, DUE_SOON_DAYS, FOUNDER_SHARE_PAID_FIRST, PARKED_CARRIES, POST_IN_NOTE, REPAY_A_PERSON,
    REPAY_BY_TODAYS_SALE, SEED_STANDS_BEHIND, SQUARE_IN_NOTE, STOOD_BEHIND_CARRIED_UNPAID, STOOD_BEHIND_PAID_BY,
    STOOD_BEHIND_UNPAID,
};
pub use dealings::{
    counterparties, dealings_with, default_seen, in_default, ledger_record, trusted_line, InDefault,
    BUYING_FROM_A_NEWCOMER, CARRIED_PAID, CARRIED_SELL, CARRIED_TO_ANCHOR, DECLINED_OWES_BUY, DECLINED_OWES_SELL,
    DECLINED_PAID, DECLINED_UNBOUGHT_BUY, DECLINED_UNBOUGHT_SELL, IN_DEFAULT, LEFT_OFF_UNBOUGHT_BUY,
    LEFT_OFF_UNBOUGHT_SELL, TOWN_BILL, TRUSTED_LINE, UNRECORDED_BILL, UNRECORDED_BUY, UNRECORDED_SELL,
};

/// What each tier has read, loaded from the repository when a run starts.
#[derive(Clone, Debug)]
pub struct Knowledge {
    pub paper: String,
    pub readme: String,
    pub wallet: String,
    /// The wallet's English for a refusal, by the ledger's code. Nobody has
    /// read this: a member sees the sentence for the refusal they hit, on the
    /// turn they hit it, which is when their wallet would show it. Sixty-four
    /// of them on every turn of every life is the same words carried for a
    /// year to be read once.
    pub errors: BTreeMap<String, String>,
}

impl Knowledge {
    pub fn load(cfg: &RunConfig) -> Result<Knowledge, String> {
        let read = |rel: &str| {
            let path = cfg.path(rel);
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
        };
        let mut paper = String::new();
        for rel in &cfg.knowledge.paper_reading {
            paper.push_str(&read(rel)?);
            paper.push_str("\n\n");
        }
        let readme_text = read("README.md")?;
        let mut readme = String::new();
        for heading in &cfg.knowledge.readme_headings {
            readme.push_str(&section(&readme_text, heading).ok_or(format!("README.md has no heading {heading:?}"))?);
            readme.push_str("\n\n");
        }
        let en: Value =
            serde_json::from_str(&read("ui/wallet/src/locales/en.json")?).map_err(|e| format!("en.json: {e}"))?;
        let mut wallet = String::new();
        for ns in &cfg.knowledge.wallet_namespaces {
            let v = en.get(ns).ok_or(format!("en.json has no namespace {ns:?}"))?;
            flatten(ns, v, &mut wallet);
        }
        let mut errors = BTreeMap::new();
        if let Some(Value::Object(map)) = en.get("errors") {
            for (code, v) in map {
                if let Value::String(text) = v {
                    errors.insert(code.clone(), text.clone());
                }
            }
        }
        Ok(Knowledge { paper, readme, wallet, errors })
    }

    /// The sha256 of what each tier is told, for the manifest.
    pub fn hashes(&self) -> Vec<(String, String)> {
        use sha2::{Digest, Sha256};
        let h = |s: &str| crate::hex(&Sha256::digest(s.as_bytes()));
        let mut errors = String::new();
        for (code, text) in &self.errors {
            errors.push_str(&format!("{code}: {text}\n"));
        }
        vec![
            ("paper".into(), h(&self.paper)),
            ("readme".into(), h(&self.readme)),
            ("wallet".into(), h(&self.wallet)),
            ("errors".into(), h(&errors)),
        ]
    }
}

/// A heading's section of a Markdown document: from the heading to the next
/// heading of the same or a higher level.
fn section(text: &str, heading: &str) -> Option<String> {
    let level = heading.chars().take_while(|c| *c == '#').count();
    let mut out = String::new();
    let mut inside = false;
    let mut fence = false;
    for line in text.lines() {
        if line.starts_with("```") {
            fence = !fence;
        }
        if !fence && line.starts_with('#') {
            let l = line.chars().take_while(|c| *c == '#').count();
            if inside && l <= level {
                break;
            }
            if line.trim() == heading.trim() {
                inside = true;
            }
        }
        if inside {
            out.push_str(line);
            out.push('\n');
        }
    }
    inside.then_some(out)
}

fn flatten(prefix: &str, v: &Value, out: &mut String) {
    match v {
        Value::String(s) => {
            out.push_str(prefix);
            out.push_str(": ");
            out.push_str(s);
            out.push('\n');
        }
        Value::Object(map) => {
            for (k, x) in map {
                flatten(&format!("{prefix}.{k}"), x, out);
            }
        }
        Value::Array(xs) => {
            for (i, x) in xs.iter().enumerate() {
                flatten(&format!("{prefix}.{i}"), x, out);
            }
        }
        _ => {}
    }
}

const REGISTER: &str = "You are the person described below. You answer and act as that person, in the first \
person, in your own register. You are not an assistant and you are not being helpful.";

const TOWN: &str = "You live in a town where people pay each other in ordinary money and, if they choose, \
also through edet, a mutual-credit ledger the community runs for itself. You hold some money. Your income \
arrives when it arrives and your bills come every month; prices move, sometimes a great deal. Some of your \
neighbours use edet and some do not, and nobody has to.

Each day you use edet you are handed a note of what has happened to you since the last time. Then you do \
whatever you want to do that day with your wallet, one thing at a time, and call end_day when you are done. \
Days can pass between the days you pick up your wallet.

What you do on the ledger lands at the end of your day. An offer waits until the other people it names sign \
it, which can take days, and one left waiting past its window can no longer go through. Standing instructions \
act for you while you are away. Your wallet shows you what the ledger lets you see: amounts on other people's \
accounts may be shown rounded up to a power of two, and you cannot see debts between other people.

Amounts of money and amounts on the ledger are written with two decimals, like \"120.50\". A due date is a \
day number. There is a public square everybody can read, and you can write privately to anybody by member \
number or address.";

/// **What everybody is told of the town's goods and hours**, where it has
/// them (`EconomyConfig::stock`): the fact of the world, not a rule of play.
const STOCKED: &str = "What you sell takes hours of your own day and, if your trade works with goods, goods you \
bought. A day's hours not sold are gone. What you cannot supply is a sale lost.";

/// What a town that has never used a ledger is told about that, when a run
/// asks for it (`TrustConfig::wary`). **A fact and no advice**: the sentence
/// that once followed it — that cash with strangers and small first amounts
/// were ordinary here — was a rule the run handed everybody, and a town told
/// how to behave measures the instruction. What a person makes of a thing
/// nobody has seen pay out is theirs.
const UNTRIED: &str = "Edet is new in this town. Most people here have never used it, and nobody yet knows from \
experience how a debt recorded on it turns out.";

/// The system prompt, as cacheable blocks: the part everybody shares first,
/// then the person's own.
pub fn system(k: &Knowledge, card: &str, tier: Tier, wary: bool, stocked: bool) -> Vec<Value> {
    let knows = match tier {
        Tier::Paper => format!("You have read the edet paper, and this is what you took from it:\n\n{}", k.paper),
        Tier::Readme => format!("You have read the project's own account of how edet works:\n\n{}", k.readme),
        Tier::Wallet => String::new(),
    };
    let mut town = TOWN.to_string();
    if stocked {
        town = format!("{town}\n\n{STOCKED}");
    }
    if wary {
        town = format!("{town}\n\n{UNTRIED}");
    }
    vec![
        json!({ "type": "text", "text": format!("{REGISTER}\n\n{town}") }),
        json!({ "type": "text", "text": format!("Your wallet explains itself in these words:\n\n{}", k.wallet) }),
        json!({ "type": "text", "text": if knows.is_empty() { "You have not read anything about edet beyond what your wallet says.".to_string() } else { knows } }),
        json!({ "type": "text", "text": format!("Who you are:\n\n{card}") }),
    ]
}

/// **The days a share of a default runs before the levy lends it**: two
/// terms (`LEG_TERMS`), as the ledger books the leg (`loss.rs`). The founder's
/// note said one term while the ledger gave two.
pub fn leg_days(st: &edet_state::state::State) -> u64 {
    st.params.min_maturity_epochs * edet_kernel::constants::LEG_TERMS
}

/// The first `at` characters of a text, marked where it was cut.
pub fn cut(text: &str, at: usize) -> String {
    if text.chars().count() <= at {
        return text.to_string();
    }
    let mut s: String = text.chars().take(at).collect();
    s.push('…');
    s
}
