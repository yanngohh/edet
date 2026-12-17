//! The read tools: what a person sees of their account, the members, the offers, the economy, the square and
//! their mail.

use serde_json::{json, Value};

use edet_state::types::ContractStatus;

use crate::fmt_minor;

use super::cover::{booked, cover_line, pays_first, row_risk};
use super::{ok, Answer, Day};

impl<'a> Day<'a> {
    // -------------------------------------------------------------- reads --
    pub(super) fn my_account(&self) -> Result<Answer, String> {
        let w = self.world;
        let p = &w.persons[self.person];
        let purse = &w.economy.purses[self.person];
        let instructions: Vec<Value> = w
            .instructions
            .iter()
            .filter(|(_, (o, _))| *o == self.person)
            .map(|(id, (_, i))| json!({ "id": id, "instruction": i }))
            .collect();
        let mut out = json!({
            "day": w.st().epoch,
            "address": p.address(),
            "cash": fmt_minor(purse.cash),
            "unpaid_bills": fmt_minor(purse.unpaid_bills()),
            "standing_instructions": instructions,
        });
        if purse.arrears_to_anchor > 0 {
            out["unpaid_bills_to_the_town_administration"] = json!(fmt_minor(purse.arrears_to_anchor));
        }
        if let Some(stock) = self.goods_and_hours() {
            out["goods_and_hours"] = stock;
        }
        match p.member {
            Some(id) => {
                out["account"] = edet_view::disclose::member(w.st(), id, Some(id));
                // **What this member stands behind and is not owed**: the
                // first purchase of a newcomer it bought from, owed to
                // somebody else, as the wallet's My Contracts lists them.
                let behind: Vec<Value> = w
                    .st()
                    .contracts
                    .values()
                    .filter(|c| c.guarantor == Some(id) && c.creditor != id && c.debtor != id)
                    .filter(|c| matches!(c.status, ContractStatus::Active | ContractStatus::Expired))
                    .map(|c| edet_view::disclose::contract_view(c, w.st(), Some(id)))
                    .collect();
                if !behind.is_empty() {
                    out["first_purchases_you_stand_behind"] = json!(behind);
                }
                // The wallet's own derived line beside the ledger's two raw
                // figures it is made of, exactly as `MyWallet` shows it.
                if let Some(n) = crate::prompt::seats_left(w, self.person) {
                    out["newcomers_you_can_bring_in"] = json!(n);
                }
            }
            None => {
                out["account"] =
                    json!("You have no account on the ledger yet. A member's first trade with you opens one.")
            }
        }
        Ok(ok(out))
    }

    /// The risk figure the wallet computes for a member row, from the row's
    /// own served fields.
    ///
    /// It reads `backing` — what the community stands behind the member
    /// altogether, which the view serves beside `capacity`, sealed the same
    /// way and present exactly where capacity is — and never the residual
    /// capacity, which has the member's own covered debt taken off already:
    /// scored against that, the debt counts twice, and a member 40% drawn read
    /// past the wallet's decline line (`edet_kernel::risk`).
    ///
    /// A row whose served open default is above dust reads "in default" in
    /// place of any figure, as the wallet labels it (`lib/riskLabel.ts`): the
    /// score has no term for a default.
    fn with_risk(&self, mut row: Value) -> Value {
        let st = self.world.st();
        let open = row
            .get("open_default")
            .and_then(Value::as_f64)
            .map_or(0, edet_state::state::State::to_minor);
        if open > st.params.dust_minor() {
            row["risk"] = json!(crate::prompt::IN_DEFAULT);
        } else if let Some(r) = row_risk(st, &row) {
            row["risk"] = json!(r);
        }
        row
    }

    pub(super) fn members(&self, input: &Value) -> Result<Answer, String> {
        let st = self.world.st();
        let after = input.get("after").and_then(Value::as_u64);
        let start = after.map(|a| a + 1).unwrap_or(0);
        let rows: Vec<Value> = st
            .members
            .range(start..)
            .take(50)
            .map(|(_, m)| {
                let (row, _) = edet_view::disclose::member_row(st, m, self.me(), &|id| Some(st.capacity_of(id)));
                self.with_risk(row)
            })
            .collect();
        Ok(ok(json!({ "members": rows, "total": st.members.len() })))
    }

    pub(super) fn member(&self, input: &Value) -> Result<Answer, String> {
        let id = input.get("member").and_then(Value::as_u64).ok_or("which member?")?;
        let st = self.world.st();
        if !st.members.contains_key(&id) {
            return Err(format!("there is no member {id}"));
        }
        let view = edet_view::disclose::member(st, id, self.me());
        let mut out = self.with_risk(view);
        if let Some(p) = self.world.person_of_member(id) {
            out["address"] = json!(self.world.persons[p].address());
        }
        Ok(ok(out))
    }

    pub(super) fn contract(&self, input: &Value) -> Result<Answer, String> {
        let id = input.get("contract").and_then(Value::as_u64).ok_or("which contract?")?;
        let st = self.world.st();
        let c = st.contracts.get(&id).ok_or(format!("there is no contract {id}"))?;
        Ok(ok(edet_view::disclose::contract_view(c, st, self.me())))
    }

    pub(super) fn offers(&self) -> Result<Answer, String> {
        let w = self.world;
        let party = w.persons[self.person].party();
        let mut view = edet_view::disclose::pending_for(w.st(), &w.pool, party);
        // **An offer past its window is shown as gone, not as waiting.** The
        // pool keeps the entry, and the ledger answers a signature on it with
        // `ET-TX-002`; shown as waiting, pilot-3's newcomers signed the same
        // expired first-trade offer day after day — 425 refusals on the
        // check, 159 stale entries by day 100 — and read it as the ledger
        // refusing THEM.
        let today = w.st().epoch;
        let mut expired = 0usize;
        for list in ["awaiting_me", "mine"] {
            if let Some(Value::Array(rows)) = view.get_mut(list) {
                let before = rows.len();
                rows.retain(|row| row["not_after_epoch"].as_u64().is_none_or(|e| e >= today));
                expired += before - rows.len();
                for row in rows {
                    let digest = row["digest"].as_str().unwrap_or_default().to_string();
                    row["ref"] = json!(&digest[..12.min(digest.len())]);
                    // What a wallet shows and what a co-signer's client needs
                    // are not the same list: the digest a person quotes is the
                    // reference, and the nonce and window exist to reproduce a
                    // signature the run makes for them.
                    if let Some(secs) = row["created_secs"].as_u64() {
                        // The pool keeps a wall time; the day it names is
                        // the ledger's, as `good_until_day` is.
                        let day = w.st().ledger_epoch_on(edet_kernel::constants::epoch_at(secs));
                        row["opened_on_day"] = json!(day);
                    }
                    if let Some(epoch) = row["not_after_epoch"].as_u64() {
                        row["good_until_day"] = json!(epoch);
                    }
                    if let Some(o) = row.as_object_mut() {
                        for machinery in ["digest", "nonce", "not_after_epoch", "initiator", "created_secs"] {
                            o.remove(machinery);
                        }
                    }
                    if let Some(meta) = crate::unhex::<32>(&digest).and_then(|d| w.offers.get(&d)) {
                        // Said to its reader where it names them, as the
                        // note's request line says it (`World::sale_to_reader`).
                        let mine = serde_json::from_value::<edet_state::tx::Tx>(row["tx"].clone())
                            .ok()
                            .and_then(|tx| w.sale_to_reader(self.person, &tx));
                        row["what"] = json!(mine.unwrap_or_else(|| meta.what.clone()));
                        row["from"] = json!(w.name_of(meta.opener));
                    }
                    // How it would be paid, and to its seller what that pays
                    // first, off one dry run, as the wallet's request card
                    // reads both (`TradeTerms.svelte`).
                    let booked = crate::unhex::<32>(&digest).and_then(|d| booked(w, self.me(), &d));
                    if let Some(cover) = cover_line(w, self.person, &row["tx"], booked) {
                        row["cover"] = json!(cover);
                    }
                    if let Some(first) = pays_first(w, self.me(), &row["tx"], booked) {
                        row["pays_first"] = json!(first);
                    }
                }
            }
        }
        if expired > 0 {
            view["expired_and_gone"] = json!(expired);
        }
        Ok(ok(view))
    }

    pub(super) fn economy(&self) -> Result<Answer, String> {
        let w = self.world;
        let purse = &w.economy.purses[self.person];
        let mut out = json!({
            "cash": fmt_minor(purse.cash),
            "unpaid_bills": fmt_minor(purse.unpaid_bills()),
            "income_every_days": purse.income_period,
            "income_cut": purse.cut_until.is_some(),
            "published": w.economy.indicator(),
        });
        if purse.arrears_to_anchor > 0 {
            out["unpaid_bills_to_the_town_administration"] = json!(fmt_minor(purse.arrears_to_anchor));
        }
        if let Some(stock) = self.goods_and_hours() {
            out["goods_and_hours"] = stock;
        }
        Ok(ok(out))
    }

    /// **What stands behind what this person sells** (`EconomyConfig::stock`),
    /// as its note says it (`prompt::day_note`'s goods and hours line): the
    /// goods it holds at cost and the sales they cover at today's prices, a
    /// full day of its work and what is left of today's, and its price; the
    /// cooperative's work and shelves. None where the town has no goods and
    /// hours, and for the administration.
    fn goods_and_hours(&self) -> Option<Value> {
        let w = self.world;
        let e = &w.economy;
        let stock = w.cfg.economy.stock?;
        let i = self.person;
        if Some(i) == e.supplier {
            return None;
        }
        let p = &e.purses[i];
        if Some(i) == e.anchor {
            return Some(json!({
                "goods_on_your_shelves_cost_you": fmt_minor(p.goods.unwrap_or_default().cost),
                "work_bought_today": fmt_minor(p.work_cost),
                "work_bought_today_is_gone_when_the_day_ends": true,
            }));
        }
        let mut out = json!({
            "a_full_day_of_your_work_sells_for": fmt_minor(e.worth(i, e.full_day(i))),
            "left_of_today": fmt_minor(e.worth(i, e.day_left(i))),
        });
        if !e.own_hours(i) {
            out["today"] = json!("you are at work for your employer");
            out["your_hours_are_your_own_again_in_days"] = json!(e.days_to_own_hours(i));
        }
        if let Some(g) = p.goods {
            let covers = (g.held as u128 * crate::world::economy::PPM as u128 / stock.goods_ppm as u128) as u64;
            out["goods_cost_you"] = json!(fmt_minor(g.cost));
            out["goods_cover_sales_of"] = json!(fmt_minor(e.worth(i, covers)));
        }
        if let Some(pct) = crate::prompt::price_pct(w, i) {
            out["your_price_today"] = json!(format!("{pct} the town's"));
        }
        Some(out)
    }

    /// Who this person knows. Not a ledger view: the town knows who its
    /// people are whether or not they hold an account, and this says which of
    /// them do — and, where trust is a relation of the town, which of them
    /// the person trusts, which is their own memory and nobody's record.
    pub(super) fn neighbours(&self) -> Result<Answer, String> {
        let w = self.world;
        if !w.social.on() {
            return Ok(ok(json!({ "everybody": true, "note": "you know everybody in this town" })));
        }
        let rows: Vec<Value> = w
            .social
            .neighbours(self.person)
            .into_iter()
            .filter(|&i| w.present(i))
            .map(|i| {
                let p = &w.persons[i];
                let mut row = json!({ "who": w.name_of(i), "member": p.member, "uses_edet": p.member.is_some() });
                if w.social.trust_on() {
                    row["you_trust_them"] = json!(w.social.trusts(self.person, i));
                }
                row
            })
            .collect();
        Ok(ok(json!({ "neighbours": rows })))
    }

    pub(super) fn square(&self) -> Result<Answer, String> {
        let w = self.world;
        let posts: Vec<Value> = w
            .square
            .iter()
            .rev()
            .take(40)
            .rev()
            .map(|s| json!({ "day": w.genesis_epoch + s.tick, "from": w.name_of(s.person), "text": s.text }))
            .collect();
        Ok(ok(json!({ "posts": posts })))
    }

    pub(super) fn mail(&self) -> Result<Answer, String> {
        let w = self.world;
        let all: Vec<&crate::world::Mail> =
            w.mail.iter().filter(|m| m.to == self.person || m.from == self.person).collect();
        let mine: Vec<Value> = all[all.len().saturating_sub(60)..]
            .iter()
            .map(|m| {
                json!({
                    "day": w.genesis_epoch + m.tick,
                    "from": if m.from == self.person { "you".to_string() } else { w.name_of(m.from) },
                    "to": if m.to == self.person { "you".to_string() } else { w.name_of(m.to) },
                    "text": m.text,
                })
            })
            .collect();
        Ok(ok(json!({ "messages": mine })))
    }
}
