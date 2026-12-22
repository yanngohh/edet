//! The act tools: each builds an act for the person, tries it at once on a copy of the world, and keeps it to be
//! applied when the day ends.

use serde_json::Value;

use edet_state::state::State;
use edet_state::types::{MemberId, ParamKey, Party, ProposalKind};

use crate::acts::{Act, ActResult, Ask, Instruction, Side};
use crate::world::stock::Short;
use crate::world::{nonce_for, Trade};
use crate::{fmt_minor, hex, parse_amount};

use super::cover::{in_kind_owed, preview, text};
use super::{Answer, Day};

/// **Why a sale on edet records no trade of the day** (`Day::on_todays_trade`),
/// where the town settles the day's trades (`EconomyConfig::settle_unrecorded`).
enum Unbacked {
    /// The session is not the person's own day and carries none of its trades.
    Elsewhere,
    /// The person's sale to them is on the buyer's note, theirs to record
    /// (`World::carried_buyer`): its own drawn sale, or the cooperative's
    /// purchase from the member paired with an order (`World::order_buyer`).
    Carried,
    /// The day draws no trade with them on that side.
    Nothing,
    /// What the person buys from them today is the home's bill from the
    /// administration, which an offer records for exactly what it comes to.
    Bill(u64),
    /// The same, and the session's earlier acts already recorded it.
    Billed(u64),
    /// More than the session's earlier acts left of the day's trade.
    Over { drawn: u64, put: u64 },
}

/// What a person is told who offers a sale on edet in a session their wallet
/// opened for the requests waiting on their signature (`World::own_day`).
const ELSEWHERE: &str = "Your wallet opened now for the requests waiting for your signature, and your day's trades \
     are on your own day's note: offer it then.";

/// What the session's earlier offers already put on edet of the day's trade,
/// said beside what it comes to.
fn already(put: u64) -> String {
    match put {
        0 => String::new(),
        _ => format!(", of which your offers today already put {} on edet", fmt_minor(put)),
    }
}

/// Why an offer of a sale with `name` records no trade of the day, and what
/// would.
fn sale_unbacked(u: Unbacked, name: &str, sells: bool) -> String {
    let what = match sells {
        true => format!("a sale on edet records today's sale to {name}, the one your note brings you"),
        false => format!("a sale on edet records today's purchase from {name}, the one your note brings you"),
    };
    match (u, sells) {
        (Unbacked::Over { drawn, put }, _) if put >= drawn => {
            format!("{what}, which comes to {}, and your offers today already put all of it on edet.", fmt_minor(drawn))
        }
        (Unbacked::Over { drawn, put }, _) => format!(
            "{what}, which comes to {}{}. Offer up to {}.",
            fmt_minor(drawn),
            already(put),
            fmt_minor(drawn.saturating_sub(put))
        ),
        (Unbacked::Bill(due), _) => format!(
            "{what}, and what you buy from them today is your bill from the town administration, {}: an offer \
             records it for exactly that.",
            fmt_minor(due)
        ),
        (Unbacked::Billed(due), _) => format!(
            "{what}, and your offers today already put your bill from the town administration, {}, on edet.",
            fmt_minor(due)
        ),
        (Unbacked::Carried, _) => format!("today's sale to {name} is on their note, theirs to record on edet."),
        (Unbacked::Elsewhere, _) => format!("{what}. {ELSEWHERE}"),
        (Unbacked::Nothing, true) => {
            format!("{what}, and you sell them nothing today. Offer it on a day your note brings a sale to them.")
        }
        (Unbacked::Nothing, false) => format!(
            "{what}, and you buy nothing from them today. Offer it on a day your note brings a purchase from them."
        ),
    }
}

impl<'a> Day<'a> {
    // --------------------------------------------------------------- acts --
    pub(super) fn act(&mut self, name: &str, input: &Value) -> Result<Answer, String> {
        let act = self.build(name, input)?;
        self.tried += 1;
        let mut note = String::new();
        if let Act::Offer { ask, required, newcomer, .. } = &act {
            if let Err(code) = preview(&self.scratch, ask, required) {
                // **An offer that would open somebody's account is not sent
                // when its sponsor cannot pay for the seat today.** The seat
                // is bonded against the SPONSOR's headroom and reach, so the
                // newcomer can do nothing about it, and an offer left waiting
                // is one they will try to sign every day it stands: pilot-3's
                // six sponsors opened 126 of them, seven were ever seated, and
                // 1,137 signatures were refused on the check for the same
                // code the sponsor had been warned of at the moment of
                // sending. Refused here, where the person who can act on it
                // is the one told.
                // A "new" key and a neighbour named by address who has no
                // row yet are the same seating, and the pre-check must read
                // the PARTIES and not the flag: pilot-4's first two offers to
                // wallet-holding neighbours went out under a note where a
                // fresh key's would have been refused.
                //
                // **Nor is any offer whose bond nobody who would sign can
                // bear.** The bond gate bills the first signer with headroom,
                // so a preview refused for its bond is one every signature
                // would meet: pilot-10's signers met it 62 times, each told in
                // the wallet's words that a day refused counts towards
                // forfeiting what they had set aside.
                let seats = required
                    .iter()
                    .any(|p| matches!(p, Party::Key(k) if self.world.st().member_of_key(k).is_none()));
                if code.starts_with("ET-BND-") {
                    // Where the town settles today's trade with them by itself
                    // (a trade of the person's own day with somebody the offer
                    // names, `World::session_trades`), paying in cash is what
                    // happens when nothing is recorded, not a thing the person
                    // does; anywhere else it is theirs to do.
                    let named = self.world.named_by(self.person, &act);
                    let settles = self.world.cfg.economy.settle_unrecorded
                        && self
                            .world
                            .session_trades(self.tick, self.person)
                            .iter()
                            .any(|t| named.contains(&t.other));
                    // An offer of the home's bill from the administration
                    // records the bill, which is owed whatever its cash.
                    let bill = self.world.recorded_by(self.person, &act).is_some_and(|(_, _, bill, _)| bill);
                    let instead = match (settles, bill) {
                        (true, true) => {
                            "Left off the ledger, today's bill from the town administration is paid to them in cash \
                             when your day ends, and what your cash cannot pay you owe them; or free some capacity \
                             and offer again another day."
                        }
                        (true, false) => {
                            "Left off the ledger, today's trade with them is paid in cash when your day ends; or free \
                             some capacity and offer again another day."
                        }
                        (false, _) => "Pay in cash today, or free some capacity and offer again another day.",
                    };
                    let why = match newcomer.is_some() || seats {
                        true => {
                            "an offer to somebody with no account is bonded against your own headroom and seat \
                                 reach, and today the ledger would refuse it"
                        }
                        false => {
                            "neither you nor they have the standing free to set aside for this offer today, so \
                                  the ledger would refuse it when signed"
                        }
                    };
                    let r = ActResult::Rejected {
                        reason: format!("{why}: {code}.{} Nothing was sent. {instead}", self.says(&code)),
                    };
                    let text = r.describe();
                    self.refused.push((act, r));
                    return Ok(Answer { text, is_error: true });
                }
                note = format!(
                    " If everybody signs as it stands today, the ledger would refuse it: {code}.{}",
                    self.says(&code)
                );
            }
        }
        // What a repayment in kind comes off as it stands, which is not the
        // contract it names where an earlier one is owed the same person.
        if let Act::Offer { ask: Ask::Repay { contract, amount_minor }, .. } = &act {
            note.push_str(&self.repay_comes_off(*contract, *amount_minor));
        }
        let r = self.scratch.run_act(self.tick, self.person, &act);
        let kept = !matches!(r, ActResult::Refused { .. } | ActResult::Rejected { .. });
        let said = match &r {
            ActResult::Refused { code } => self.says(code),
            // What the ledger did with a sale this act completed, on the copy.
            ActResult::Applied { tx_id, .. } => self
                .scratch
                .sales
                .iter()
                .find(|s| &s.tx_id == tx_id)
                .map_or(String::new(), |s| format!(". {}", self.scratch.paid_line(s))),
            _ => String::new(),
        };
        let text = format!(
            "{}{}{}{}",
            r.describe(),
            said,
            note,
            if kept { " It takes effect when your day ends, if the ledger still allows it then." } else { "" }
        );
        if kept {
            self.acts.push(act);
        } else {
            self.refused.push((act, r));
        }
        Ok(Answer { text, is_error: !kept })
    }

    /// **What a repayment of `amount` naming `contract` comes off, as it
    /// stands**: what the person owes that contract's creditor in kind,
    /// earliest due first (`in_kind_owed`).
    fn repay_comes_off(&self, contract: u64, amount: u64) -> String {
        let st = self.world.st();
        let (Some(me), Some(c)) = (self.me(), st.contracts.get(&contract)) else { return String::new() };
        let mut left = amount;
        let mut parts = Vec::new();
        for (id, reach, _) in in_kind_owed(st, me, c.creditor) {
            if left == 0 {
                break;
            }
            let take = reach.min(left);
            parts.push(format!("contract {id} by {}", fmt_minor(take)));
            left -= take;
        }
        match parts.is_empty() {
            true => String::new(),
            false => format!(
                " Signed as it stands, it pays down what you owe them in kind, earliest due first: {}.",
                parts.join(", ")
            ),
        }
    }

    /// What the wallet puts on the screen beside a refusal code, where it has
    /// words for that one.
    fn says(&self, code: &str) -> String {
        match self.errors.get(code) {
            Some(text) => format!(" Your wallet says: {text}"),
            None => String::new(),
        }
    }

    fn build(&self, name: &str, input: &Value) -> Result<Act, String> {
        let s = |k: &str| input.get(k).and_then(Value::as_str).map(str::trim).unwrap_or("");
        let n = |k: &str| input.get(k).and_then(Value::as_u64);
        let amount = |k: &str| {
            let raw = input.get(k).map(|v| match v {
                Value::String(x) => x.clone(),
                other => other.to_string(),
            });
            raw.as_deref()
                .and_then(parse_amount)
                .filter(|a| *a > 0)
                .ok_or(format!("\"{k}\" is not an amount"))
        };
        let me = || self.me().ok_or("you have no account on the ledger yet".to_string());
        let person_to = |k: &str| {
            let raw = input.get(k).map(|v| match v {
                Value::String(x) => x.clone(),
                other => other.to_string(),
            });
            raw.as_deref()
                .and_then(|r| self.world.resolve(r))
                .ok_or(format!("nobody is known by that {k}"))
        };
        match name {
            "offer_sale" => {
                let me = me()?;
                let other = self.side(s("counterparty"))?;
                let days = n("days").ok_or("days until it falls due?")?;
                let amount_minor = amount("amount")?;
                let mine = Side::Member(me);
                let (ask, sells) = match s("you_are") {
                    "seller" => (Ask::Sell { seller: mine, buyer: other, amount_minor, term: days }, true),
                    "buyer" => (Ask::Sell { seller: other, buyer: mine, amount_minor, term: days }, false),
                    who => return Err(format!("you_are {who:?} does not fit this offer")),
                };
                // **A sale on edet is a trade of the day** (`World::recorded_by`):
                // where the town draws each person's trades and settles them
                // (`settle_unrecorded`), a sale between two people of the town
                // is the one their day drew, for no more than the day's other
                // offers left of it. One with no such trade behind it delivers
                // nothing the town has, and the ledger moves all the same:
                // probe 22 booked 43, 5,560.39, among them 8 debtors' sales to
                // a creditor that cleared 656.32 of what they owed in kind, and
                // 9 sales to the cooperative it paid 2,163.18 for out of its
                // balance. A stranger brought in as "new" has no day the town
                // drew, and the sale that seats one stands as offered.
                if self.world.cfg.economy.settle_unrecorded {
                    let with = match other {
                        Side::Member(id) => Some(self.scratch.person_of_member(id)),
                        Side::Person(i) => Some(Some(i)),
                        Side::Newcomer { .. } => None,
                    };
                    if let Some(with) = with {
                        let r = match with {
                            Some(o) => self.on_todays_trade(o, sells, amount_minor),
                            None => Err(Unbacked::Nothing),
                        };
                        if let Err(u) = r {
                            let name = with.map_or("them".to_string(), |o| self.world.name_of(o));
                            return Err(sale_unbacked(u, &name, sells));
                        }
                    }
                }
                if sells {
                    self.can_supply(amount_minor)?;
                }
                self.ledger_act(me, ask)
            }
            "repay" => {
                let me = me()?;
                let contract = n("contract").ok_or("which contract?")?;
                let c = self
                    .world
                    .st()
                    .contracts
                    .get(&contract)
                    .ok_or(format!("there is no contract {contract}"))?;
                // The contract names the creditor, as the Repay button on a
                // wallet's own debt does; a contract somebody else owes on
                // names nobody this person could repay.
                if c.debtor != me || c.creditor == me {
                    return Err(format!("you do not owe anybody on contract {contract}"));
                }
                // **A repayment in kind reaches only what the debtor owes
                // that person in kind** (`edet_state::in_kind_part`), earliest
                // due first, whichever contract is named: never a debt to the
                // community, nor the part of a defaulted piece its holder
                // still owes a share for. A contract it cannot reach is
                // refused with why, and with what it would reach instead.
                let creditor = c.creditor;
                let st = self.world.st();
                let name = self
                    .world
                    .person_of_member(creditor)
                    .map_or(format!("member {creditor}"), |p| self.world.name_of(p));
                let reachable = in_kind_owed(st, me, creditor);
                let owed: u64 = reachable.iter().map(|&(_, r, _)| r).sum();
                let listed = || {
                    reachable
                        .iter()
                        .map(|&(id, r, due)| format!("contract {id}, {}, due day {due}", fmt_minor(r)))
                        .collect::<Vec<_>>()
                        .join("; ")
                };
                if edet_state::in_kind_part(st, c) == 0 {
                    let why = if c.creditor_part() == 0 {
                        format!(
                            "contract {contract} is owed to the community, and no repayment in kind reaches a debt \
                             to the community: negative debt you are paid on edet pays it, from a buyer's balance \
                             or the community's cover for them"
                        )
                    } else {
                        format!(
                            "{name} still owes the community its share of the default on contract {contract}, and \
                             until that is paid no repayment in kind reaches it: negative debt you are paid on edet \
                             does, from a buyer's balance or the community's cover for them"
                        )
                    };
                    return Err(match owed {
                        0 => format!("{why}. You owe {name} nothing a repayment in kind reaches."),
                        _ => format!("{why}. What you owe {name} in kind, earliest due first: {}.", listed()),
                    });
                }
                // A sale for more than the IOUs books a new purchase, which is
                // an ordinary sale and not a payment: the wallet's pay form
                // stops at what is owed, and so does this.
                let amount_minor = amount("amount")?;
                if amount_minor > owed {
                    return Err(format!(
                        "what you owe them in kind comes to {} in all ({}); a sale for more books a new purchase — \
                         offer a sale for that",
                        fmt_minor(owed),
                        listed()
                    ));
                }
                // **A repayment in kind is the day's sale to the creditor**,
                // delivered in place of being paid for it (`World::recorded_by`):
                // where the town draws each person's trades and settles them
                // (`settle_unrecorded`), what a debtor delivers is what its day
                // drew it to sell them, for no more than that, and the rest of
                // that sale is paid as any part left off edet is. One with no
                // such sale behind it delivered nothing the town has: probe
                // 22's cooperative signed two, 63.48 cleared for nothing, and
                // declined four, "I have not received the goods or service
                // this repayment is meant to discharge". A sale to the creditor
                // its own note carries (`carried_buyer`) is the creditor's to
                // record, and what it pays on edet reaches what is owed in kind
                // first by itself.
                if self.world.cfg.economy.settle_unrecorded {
                    let what = format!("a repayment in kind is what you deliver {name} in place of being paid for it");
                    let r = match self.world.person_of_member(creditor) {
                        Some(to) => self.on_todays_trade(to, true, amount_minor),
                        None => Err(Unbacked::Nothing),
                    };
                    match r {
                        Ok(()) => {}
                        Err(Unbacked::Over { drawn, put }) if put >= drawn => {
                            return Err(format!(
                                "{what}: today's sale to them, which comes to {}, and your offers today already put \
                                 all of it on edet.",
                                fmt_minor(drawn)
                            ));
                        }
                        Err(Unbacked::Over { drawn, put }) => {
                            return Err(format!(
                                "{what}: today's sale to them, which comes to {}{}. Repay up to {}.",
                                fmt_minor(drawn),
                                already(put),
                                fmt_minor(drawn.saturating_sub(put))
                            ));
                        }
                        Err(Unbacked::Carried) => {
                            return Err(format!(
                                "{what}: today's sale to them is on their note, theirs to record on edet, and what \
                                 they pay you on edet for it goes first to what you owe them in kind."
                            ));
                        }
                        Err(Unbacked::Elsewhere) => return Err(format!("{what}: today's sale to them. {ELSEWHERE}")),
                        Err(Unbacked::Nothing | Unbacked::Bill(_) | Unbacked::Billed(_)) => {
                            return Err(format!(
                                "{what}: today's sale to them, and you sell them nothing today. Offer it on a day \
                                 your trade is a sale to them."
                            ));
                        }
                    }
                }
                self.can_supply(amount_minor)?;
                self.ledger_act(me, Ask::Repay { contract, amount_minor })
            }
            "extend_contract" => {
                let me = me()?;
                let contract = n("contract").ok_or("which contract?")?;
                let new_maturity_epoch = n("new_due_day").ok_or("which day?")?;
                self.ledger_act(me, Ask::Extend { contract, new_maturity_epoch })
            }
            "sign_offer" | "decline_offer" => {
                let digest = self.digest_of(s("ref"), name == "decline_offer")?;
                Ok(if name == "sign_offer" { Act::Sign { digest } } else { Act::Decline { digest } })
            }
            "declare_seed" => {
                let me = me()?;
                self.ledger_act(me, Ask::Declare { seed_minor: amount("seed")? })
            }
            "propose" => {
                let me = me()?;
                let proposal = match s("kind") {
                    "param_change" => {
                        let key = match s("key") {
                            "RiskK" => ParamKey::RiskK,
                            "SealAmounts" => ParamKey::SealAmounts,
                            "BondFraction" => ParamKey::BondFraction,
                            "StakeDecay" => ParamKey::StakeDecay,
                            "SeedRate" => ParamKey::SeedRate,
                            "CoverHorizon" => ParamKey::CoverHorizon,
                            "FadeTerms" => ParamKey::FadeTerms,
                            "SeatFraction" => ParamKey::SeatFraction,
                            "StakeFraction" => ParamKey::StakeFraction,
                            "PassLife" => ParamKey::PassLife,
                            "CoverWindow" => ParamKey::CoverWindow,
                            other => return Err(format!("no parameter {other:?}")),
                        };
                        let raw = input.get("value").map(|v| match v {
                            Value::String(x) => x.clone(),
                            other => other.to_string(),
                        });
                        let value: f64 = raw.as_deref().and_then(|x| x.trim().parse().ok()).ok_or("what value?")?;
                        ProposalKind::ParamChange { key, value }
                    }
                    "redenominate" => ProposalKind::Redenominate {
                        num: n("num").ok_or("the numerator?")?,
                        den: n("den").ok_or("the denominator?")?,
                    },
                    "suspend" => ProposalKind::Suspend { member: n("member").ok_or("which member?")? },
                    "unsuspend" => ProposalKind::Unsuspend { member: n("member").ok_or("which member?")? },
                    "seed_amendment" => ProposalKind::SeedAmendment { amount: State::from_minor(amount("amount")?) },
                    other => return Err(format!("no proposal of kind {other:?}")),
                };
                self.ledger_act(me, Ask::Propose { proposal })
            }
            "assent" => {
                let me = me()?;
                self.ledger_act(me, Ask::Assent { proposal: n("proposal").ok_or("which proposal?")? })
            }
            "support" => {
                let me = me()?;
                let entries: Vec<(MemberId, f64)> = input
                    .get("beneficiaries")
                    .and_then(Value::as_array)
                    .ok_or("whom?")?
                    .iter()
                    .filter_map(|e| Some((e.get("member")?.as_u64()?, e.get("weight")?.as_f64()?)))
                    .collect();
                self.ledger_act(me, Ask::ListBeneficiaries { entries })
            }
            "register_guardians" => {
                let me = me()?;
                let guardians: Vec<MemberId> = input
                    .get("guardians")
                    .and_then(Value::as_array)
                    .ok_or("whom?")?
                    .iter()
                    .filter_map(Value::as_u64)
                    .collect();
                let threshold = n("threshold").ok_or("how many?")? as u32;
                let veto_window_epochs = self.world.st().params.min_maturity_epochs;
                self.ledger_act(me, Ask::RegisterGuardians { guardians, threshold, veto_window_epochs })
            }
            "leave_ledger" => self.ledger_act(me()?, Ask::Exit),
            "pay_cash" => Ok(Act::PayCash {
                to: person_to("to")?,
                amount_minor: amount("amount")?,
                note: s("note").chars().take(500).collect(),
            }),
            "post" => Ok(Act::Post { text: text(s("text"))? }),
            "message" => Ok(Act::Message { to: person_to("to")?, text: text(s("text"))? }),
            "diary" => Ok(Act::Diary { text: text(s("text"))? }),
            "set_instruction" => {
                // Nothing that pays a debt: `Instruction` says why neither
                // side of a repayment can be left to a device.
                let instruction = match s("kind") {
                    "accept_from" => Instruction::AcceptFrom {
                        member: n("member").ok_or("which member?")?,
                        max_amount_minor: amount("max_amount")?,
                    },
                    other => return Err(format!("no instruction of kind {other:?}")),
                };
                Ok(Act::SetInstruction { instruction })
            }
            "revoke_instruction" => Ok(Act::RevokeInstruction { id: n("id").ok_or("which instruction?")? }),
            other => Err(format!("there is no tool called {other}")),
        }
    }

    /// Whom an offer names. A member by number or address; a person of the
    /// town with no account by address, whom this trade seats; `"new"` for a
    /// stranger the offer itself brings into the town. An address with no
    /// row used to be refused here as "that person has no account yet",
    /// against a note that said a trade recorded with them would open one,
    /// and every seat of three pilots was a minted stranger for it.
    fn side(&self, who: &str) -> Result<Side, String> {
        if who.eq_ignore_ascii_case("new") {
            // **"new" is a stranger, never somebody the note names.** Pilot-9's
            // people typed it for the town's own account-less trade partners
            // on 29 of 30 offers, the amount their note carried for that
            // person: each minted a stranger the town never had, seated in
            // place of the neighbour, who stayed outside.
            let named: Vec<String> = self
                .world
                .session_trades(self.tick, self.person)
                .iter()
                .filter(|t| self.world.persons[t.other].member.is_none())
                .map(|t| self.world.persons[t.other].address())
                .collect();
            if !named.is_empty() {
                return Err(format!(
                    "\"new\" brings in a stranger the town has not met. Your trade today is with {}, who has no \
                     account yet: name them by that address to record it with them",
                    named.join(" and ")
                ));
            }
            let p = &self.scratch.persons[self.person];
            return Ok(Side::Newcomer { owner: self.person, n: p.minted });
        }
        let i = self.world.resolve(who).ok_or(format!("nobody is known as {who:?}"))?;
        if i == self.person {
            return Err("that is you".into());
        }
        Ok(match self.scratch.persons[i].member {
            Some(id) => Side::Member(id),
            None => Side::Person(i),
        })
    }

    /// **Whether a sale on edet of `amount` between this person and `other`
    /// records a trade of the day**, the person on the side `sells` says,
    /// where the town settles the day's trades: the trade the session carries
    /// with them on that side (`World::session_trades`), for no more than the
    /// session's earlier acts left of it; or, a purchase, the home's bill
    /// from the administration for exactly what it comes to. The earlier acts
    /// are summed as the day's settling sums them (`World::recorded_by`): a
    /// bill by the first act that records it, and a purchase of its amount
    /// after that like any other.
    fn on_todays_trade(&self, other: usize, sells: bool, amount: u64) -> Result<(), Unbacked> {
        if !self.world.own_day(self.tick, self.person) {
            return Err(Unbacked::Elsewhere);
        }
        let (mut put, mut billed) = (0u64, false);
        for a in &self.acts {
            match self.world.recorded_by(self.person, a) {
                Some((o, s, true, _)) if o == other && s == sells && !billed => billed = true,
                Some((o, s, _, x)) if o == other && s == sells => put = put.saturating_add(x),
                _ => {}
            }
        }
        let trades = self.world.session_trades(self.tick, self.person);
        let with = |t: &&Trade| t.other == other && (t.seller == self.person) == sells;
        let bill = trades.iter().filter(with).find(|t| t.bill).map(|t| t.amount);
        if bill == Some(amount) && !billed {
            return Ok(());
        }
        match trades.iter().filter(with).find(|t| !t.bill) {
            Some(t) if amount > t.amount.saturating_sub(put) => Err(Unbacked::Over { drawn: t.amount, put }),
            Some(_) => Ok(()),
            None => match bill {
                Some(due) if billed => Err(Unbacked::Billed(due)),
                Some(due) => Err(Unbacked::Bill(due)),
                None if sells
                    && (self.world.carried_buyer(self.person) == Some(other)
                        || self.world.order_buyer(self.person) == Some(other)) =>
                {
                    Err(Unbacked::Carried)
                }
                None => Err(Unbacked::Nothing),
            },
        }
    }

    /// **A seller offers no more than it can supply today**
    /// (`EconomyConfig::stock`, `Economy::supply`): its goods and its day as
    /// the session's acts so far leave them. What it is told is its own fact,
    /// as its note says it.
    fn can_supply(&self, amount: u64) -> Result<(), String> {
        let economy = &self.scratch.economy;
        let s = economy.supply(self.person, amount, None);
        let Some(short) = s.short else { return Ok(()) };
        let why = match short {
            Short::Goods => "your goods cover no more",
            Short::Hours if !economy.own_hours(self.person) => "your hours today are your employer's",
            Short::Hours => "your day has no more work left in it",
            Short::Held => "that is all you hold",
        };
        Err(match s.amount {
            0 => format!("You can supply none of it today: {why}."),
            a => format!("You can supply {} of it today: {why}. Offer up to that.", fmt_minor(a)),
        })
    }

    /// The act a ledger ask becomes: a transaction only the person signs goes
    /// straight to the ledger, and one that needs anybody else waits in the
    /// pool for them.
    fn ledger_act(&self, me: MemberId, ask: Ask) -> Result<Act, String> {
        let st = self.scratch.st();
        let composed = self.scratch.compose(me, &ask);
        let fresh: Vec<Party> = composed
            .signers
            .iter()
            .filter(|k| st.member_of_key(k).is_none())
            .map(|k| Party::Key(*k))
            .collect();
        if composed.asks.is_empty() && fresh.is_empty() {
            return Ok(Act::Solo { ask });
        }
        let mut required = vec![Party::Member(me)];
        for a in composed.asks.iter().filter(|a| a.required) {
            let p = Party::Member(a.ask.member);
            if !required.contains(&p) {
                required.push(p);
            }
        }
        required.extend(fresh);
        let optional: Vec<Party> = composed
            .asks
            .iter()
            .filter(|a| !a.required)
            .map(|a| Party::Member(a.ask.member))
            .filter(|p| !required.contains(p))
            .collect();
        if !optional.is_empty() && preview(&self.scratch, &ask, &required).is_err() {
            let mut wider = required.clone();
            wider.extend(optional);
            if preview(&self.scratch, &ask, &wider).is_ok() {
                required = wider;
            }
        }
        let newcomer = ask.newcomer().map(|_| self.scratch.persons.len());
        let epoch = st.epoch;
        Ok(Act::Offer {
            ask,
            required,
            nonce: nonce_for(self.tick, self.person, self.tried),
            not_after_epoch: epoch + edet_kernel::constants::MAX_TX_LIFETIME_EPOCHS,
            newcomer,
        })
    }

    /// The full digest of an offer the person may sign or decline, from the
    /// reference they were shown.
    fn digest_of(&self, reference: &str, mine_too: bool) -> Result<String, String> {
        let reference = reference.trim().trim_start_matches("0x").to_ascii_lowercase();
        if reference.len() < 8 {
            return Err("that reference is too short".into());
        }
        let w = &self.scratch;
        let (awaiting, mine) = w.pool.for_party(w.st(), w.persons[self.person].party());
        let mut all: Vec<[u8; 32]> = awaiting.iter().map(|(d, _)| *d).collect();
        if mine_too {
            all.extend(mine.iter().map(|(d, _)| *d));
        }
        let hits: Vec<String> = all.iter().map(|d| hex(d)).filter(|h| h.starts_with(&reference)).collect();
        match hits.as_slice() {
            [one] => Ok(one.clone()),
            [] => Err("no offer with that reference is waiting for you".into()),
            _ => Err("that reference matches more than one offer".into()),
        }
    }
}
