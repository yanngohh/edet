//! **The control.** Trades, pays what it owes by its date — selling to
//! whoever can pay, since any balance it receives pays its debts down — spends
//! its balance when it acts, and applies the wallet's own acceptance rule
//! to everybody who asks it for credit.
//!
//! Every other archetype's figure is a ratio against a population of these,
//! aged identically — so what this one does is the denominator of the whole
//! crate, and a behaviour here that is not the ledger's own reading of a
//! quantity is an error in every figure downstream.

use std::collections::BTreeSet;

use edet_kernel::constants as k;
use edet_state::state::State;
use edet_state::types::*;

use super::Seating;
use crate::intent::{AgentRef, Ask, Intent, Role};
use crate::rng::Rng;
use crate::strategy::{AgentView, Probe, Strategy};

/// **How many epochs ahead a member acts on a debt**: the wallet's due-soon
/// notice (`ui/wallet/src/lib/due.ts::DUE_SOON_EPOCHS`), which is what tells a
/// real member a debt is coming.
pub const DUE_SOON_EPOCHS: u64 = 3;

#[derive(Clone, Debug)]
pub struct Params {
    /// Probability of opening a trade in a tick.
    pub rate: f64,
    pub mean_amount_minor: u64,
    /// `(term_epochs, cumulative_percent)`, summing to 100. The shortest may
    /// not go below `min_maturity_epochs`, which no `ParamKey` reaches.
    pub terms: Vec<(u64, u64)>,
    /// Share of trades taken as the creditor rather than the debtor.
    pub lend_share: f64,
    /// What the wallet does with a cold start: it holds it for a human, and
    /// this is how often the human says yes.
    pub carry_newcomer: f64,
    pub arb_share: f64,
    /// **How often this member brings a NEWCOMER in** — lends to a key that
    /// has no row yet, seating it. Zero by default, because most presets are
    /// about a community that already exists and a newcomer stream would
    /// change every one of their scenes.
    ///
    /// It is the honest counterpart of the farm's wash, and the two are the
    /// same reading per member: both hold one seat unit of the seater's reach
    /// for as long as the row exists. What separates them is not the ledger's
    /// arithmetic but what the row goes on to do, so a preset that turns this
    /// up is measuring whether the seat ceiling refuses an ORDINARY community
    /// before it refuses a farm. What an honest newcomer does is repay: the
    /// greeter controls the row it seated and discharges what it owes on its
    /// maturity, exactly as it does its own.
    pub greet: f64,
    /// What a greeting trade carries.
    pub greet_amount_minor: u64,
    /// **A deliberate malformation, at a small rate, on purpose.** A
    /// population whose traffic is junk-free never produces
    /// `refused["ET-CTR-005"]`, so dropping the maturity floor from `accept`
    /// changes no summary and the corpus is not the mutation detector it
    /// claims to be. This is the rate at which the honest trader draws a term
    /// one epoch below the floor — a fat finger, and the one refusal code a
    /// working community really does see.
    pub junk_rate: f64,
    /// **Share of trades recorded as a PURCHASE** (`Sale`) rather than a loan,
    /// as the wallet records every trade. Zero by default, so every preset
    /// draws exactly what it did.
    pub sell_share: f64,
    /// **A bad season**: from this tick on (zero: never) the member sells
    /// nothing, buys nothing and takes no new credit — nobody buys what it
    /// makes, which is the case support exists for.
    pub season_from: u64,
    /// Beneficiaries this member lists at `list_at`, sharing `benef_share` of
    /// its sales proceeds equally between them.
    pub benef: Vec<MemberId>,
    pub benef_share: f64,
    pub list_at: u64,
    /// **How much uncovered risk a creditor takes on**: it lends with
    /// probability `exp(−(U / K)²)`, `U` the part of the claim the debtor's
    /// capacity does not reach and `K` this scale. A small uncovered part
    /// passes almost always and a large one almost never: at the default,
    /// the mean trade, 50.00 uncovered is taken 78% of the time, 100.00 37%,
    /// 150.00 11% and 200.00 2%. Zero takes any amount, and draws nothing.
    pub risk_scale_minor: u64,
    /// **Whether a carried piece falling due is netted in kind with its
    /// holder** (`sale::carry`), which rests on the holder signing: the
    /// ledger allows it and does not compel it. True by default; false pays
    /// the piece only by selling, as `edet-swarm carry` reads it.
    pub nets_carried: bool,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            rate: 0.35,
            mean_amount_minor: 10_000,
            terms: vec![(30, 60), (60, 90), (90, 100)],
            lend_share: 0.5,
            carry_newcomer: 0.5,
            arb_share: 0.05,
            greet: 0.0,
            greet_amount_minor: 5_000,
            junk_rate: 0.01,
            sell_share: 0.0,
            season_from: 0,
            benef: Vec::new(),
            benef_share: 0.3,
            list_at: 0,
            risk_scale_minor: 10_000,
            nets_carried: true,
        }
    }
}

pub struct Honest {
    p: Params,
    me: MemberId,
    agent: usize,
    /// Keys greeted so far, so two greetings in one run name two keys.
    greeted: u32,
    /// Rows this agent owed that the sweep expired, each with the epoch it
    /// was first seen so — a row stays `Expired` until it is paid, so a
    /// per-tick count would report the same default as many defaults.
    expired_since: std::collections::BTreeMap<ContractId, u64>,
    /// Those left unpaid for a whole term.
    stuck: std::collections::BTreeSet<ContractId>,
    /// Of the two, the rows on its own seat rather than a newcomer's it
    /// greeted.
    own_fell: u64,
    own_stuck: u64,
    /// Whether it ever stood as creditor on credit the community covered.
    covered_as_creditor: bool,
    settled: u64,
}

impl Honest {
    pub fn new(p: Params, at: &Seating) -> Self {
        Honest {
            p,
            me: at.seat,
            agent: at.agent,
            greeted: 0,
            expired_since: Default::default(),
            stuck: Default::default(),
            own_fell: 0,
            own_stuck: 0,
            covered_as_creditor: false,
            settled: 0,
        }
    }

    /// **Does this seller take the part a purchase leaves it?** What the
    /// wallet shows at the decision: the buyer pays from its balance first,
    /// then its capacity covers what it can within the cover horizon and
    /// nothing past it, and the rest is an IOU the seller holds. A purchase
    /// paid whole draws nothing, so a community inside its capacity replays as
    /// it did.
    /// **The wallet's covered lane**: a purchase the buyer's capacity covers
    /// whole, within the cover horizon, from a buyer carrying no open
    /// default (`autosign.ts::judgeEntry`). The wallet signs it at or below
    /// `WALLET_ACCEPT` and holds it above, never declining it; the member
    /// reading a held one signs it, since it pays them at once and its
    /// default is the seed's. So it is signed, by the rule or by the member.
    fn covered_whole(view: &AgentView, debtor: MemberId, amount: u64, term: u64) -> bool {
        let dust = view.st.params.dust_minor();
        term <= view.st.params.cover_horizon_epochs()
            && view.st.members.get(&debtor).is_some_and(|m| m.rep.open_default <= dust)
            && view.capacity_minor(debtor) >= amount
    }

    fn takes_uncovered(
        &self,
        view: &AgentView,
        debtor: Option<MemberId>,
        amount: u64,
        term: u64,
        rng: &mut Rng,
    ) -> bool {
        let horizon = view.st.params.cover_horizon_epochs();
        let held = debtor.and_then(|id| view.st.members.get(&id)).map_or(0, |m| m.pos);
        let covered = match debtor {
            Some(id) if term <= horizon => held.saturating_add(view.capacity_minor(id)).min(amount),
            Some(_) => held.min(amount),
            None => 0,
        };
        let uncovered = amount - covered;
        if uncovered == 0 || self.p.risk_scale_minor == 0 {
            return true;
        }
        let x = uncovered as f64 / self.p.risk_scale_minor as f64;
        rng.chance((-x * x).exp())
    }

    fn term(&self, rng: &mut Rng) -> u64 {
        let roll = rng.below(100);
        self.p
            .terms
            .iter()
            .find(|&&(_, cum)| roll < cum)
            .map(|&(t, _)| t)
            .unwrap_or(k::MIN_MATURITY_EPOCHS)
    }

    /// A panel of members the seed reaches, neither of them a party. An
    /// arbiter is billed on their own standing, so a panel of free keys
    /// attests nothing.
    fn panel(&self, view: &AgentView, other: MemberId, amount_minor: u64) -> Option<ArbTermsWire> {
        let arbiters: BTreeSet<MemberId> = view
            .active()
            .into_iter()
            .filter(|&id| id != self.me && id != other && view.established(id))
            .take(3)
            .collect();
        if arbiters.len() < 2 {
            return None;
        }
        Some(ArbTermsWire { quorum: 2, window_epochs: 120, award_cap: State::from_minor(amount_minor), arbiters })
    }
}

impl Honest {
    fn in_season(&self, view: &AgentView) -> bool {
        self.p.season_from > 0 && view.tick >= self.p.season_from
    }
}

/// **Who buys what falls due**: up to three peers of four drawn, the ones
/// with the most to spend first — a balance, then what the community
/// covers them for — each taking what it can, until `due` is placed. A
/// peer with nothing to spend pays with an IOU, which pays no debt, so it
/// is not asked. Nobody in a bad season is a buyer.
pub(super) fn buyers_for(view: &AgentView, seat: MemberId, due: u64, rng: &mut Rng) -> Vec<(MemberId, u64)> {
    buyers_among(view, &view.counterparties(), seat, due, rng)
}

/// `buyers_for`, drawn from `pool` alone: a strategy that keeps its money
/// among its own members names them.
pub(super) fn buyers_among(
    view: &AgentView,
    pool: &[MemberId],
    seat: MemberId,
    due: u64,
    rng: &mut Rng,
) -> Vec<(MemberId, u64)> {
    let peers: Vec<MemberId> = pool.iter().copied().filter(|&p| p != seat).collect();
    let mut drawn: Vec<(u64, MemberId)> = Vec::new();
    for _ in 0..4 {
        if let Some(&p) = rng.pick(&peers) {
            if drawn.iter().all(|&(_, q)| q != p) {
                let pos = view.st.members.get(&p).map_or(0, |m| m.pos);
                drawn.push((pos.saturating_add(view.capacity_minor(p)), p));
            }
        }
    }
    drawn.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let dust = view.st.params.dust_minor();
    let mut left = due;
    let mut out = Vec::new();
    for (spend, p) in drawn.into_iter().take(3) {
        if left <= dust || spend <= dust {
            break;
        }
        let a = spend.min(left);
        out.push((p, a));
        left -= a;
    }
    out
}

impl Strategy for Honest {
    fn name(&self) -> &'static str {
        "honest"
    }

    fn act(&mut self, view: &AgentView, rng: &mut Rng) -> Vec<Intent> {
        let me = self.me;
        let Some(m) = view.st.members.get(&me) else { return Vec::new() };
        if m.status == MemberStatus::Exited {
            return Vec::new();
        }
        // **A non-Active member may still discharge**, and must: being paid,
        // repaying an IOU and exit are open to it for exactly that reason,
        // and a strategy that stopped paying under sanction would turn a
        // suspension into the default it is not.
        let dust = view.st.params.dust_minor();
        let mut out = Vec::new();
        if view.tick == self.p.list_at && !self.p.benef.is_empty() {
            let each = self.p.benef_share / self.p.benef.len() as f64;
            out.push(Intent::ListBeneficiaries(self.p.benef.iter().map(|&b| (b, each)).collect()));
        }
        if self.in_season(view) {
            return out;
        }
        let originating = m.status == MemberStatus::Active;

        // Everything due, paid in full, on EVERY seat this agent controls:
        // its own, and each newcomer it greeted. A greeted row is claimed by
        // its greeter, so nobody else will ever pay what it owes — and a
        // newcomer who borrows and never repays is not the honest onboarding a
        // greeting stands for. With `greet` at zero the agent controls its own
        // seat alone.
        //
        // **A debt is paid by selling to whoever can pay.** What falls due
        // within the wallet's notice (`DUE_SOON_EPOCHS`) is sold to the peers
        // with the most to spend — a balance, then what the community covers
        // them for — because any balance a member receives pays down what it
        // owes, to the community or to a creditor, earliest due first. Sold
        // ahead of the day, since nothing but a sale pays a debt down and a
        // day's buyers may not carry all of it. An IOU past its date, and a
        // carried piece falling due (`sale::carry`), is also netted with its
        // creditor in kind, which is free and the recovery path: the creditor
        // signs, as any creditor being paid does.
        for &seat in view.seats() {
            let mut due: u64 = 0;
            for cid in view.debts_of(seat) {
                let Some(c) = view.st.contracts.get(&cid) else { continue };
                if c.outstanding <= dust || c.maturity_epoch > view.epoch() + DUE_SOON_EPOCHS {
                    continue;
                }
                // In kind only what its holder may take so
                // (`edet_state::in_kind_part`): a seed member holding a
                // defaulter's piece nets it only above the leg it still owes
                // the community for it, and the rest is paid by selling, as
                // any debt is. A carried piece nets whole.
                let in_kind = if (c.status == ContractStatus::Expired || (c.carried() && self.p.nets_carried))
                    && c.creditor != seat
                {
                    edet_state::in_kind_part(view.st, c).min(c.outstanding)
                } else {
                    0
                };
                if in_kind > dust {
                    out.push(Intent::Repay { contract: cid, amount_minor: in_kind });
                }
                due += c.outstanding - in_kind;
            }
            if due > dust {
                for (buyer, amount) in buyers_for(view, seat, due, rng) {
                    out.push(Intent::Sell {
                        seller: AgentRef::Member(seat),
                        buyer: AgentRef::Member(buyer),
                        amount_minor: amount,
                        term: self.term(rng),
                    });
                }
            }
        }

        // **What a member holds it spends**, from a peer's shop, whenever it
        // acts: held, it pays nobody's debt down, and the negative debt held
        // longest is the first a default's leg takes.
        let expiring = m.pos;
        if originating && expiring > dust {
            let peers = view.counterparties();
            if let Some(&shop) = rng.pick(&peers) {
                out.push(Intent::Sell {
                    seller: AgentRef::Member(shop),
                    buyer: AgentRef::Member(me),
                    amount_minor: expiring,
                    term: self.term(rng),
                });
            }
        }

        // **An arbiter's duty, taken on its own initiative**, on every seat it
        // controls for the same reason. The amount is the arbiter's own
        // judgement, so nobody can ask for it: an ask carries the EMITTER's
        // amount, which is the collusion the late-defaulter archetype exists
        // to measure. An honest panel member with no evidence of non-delivery
        // attests nothing owed.
        for &seat in view.seats() {
            for cid in view.panels_of(seat) {
                let Some(c) = view.st.contracts.get(&cid) else { continue };
                if c.arb_attestations.contains_key(&seat) || c.status != ContractStatus::Expired {
                    continue;
                }
                let attest = Intent::ArbAttest { contract: cid, amount_minor: 0 };
                out.push(if seat == me { attest } else { Intent::As { member: seat, intent: Box::new(attest) } });
            }
        }

        // One trade, with a counterparty drawn uniformly from the Active
        // members this agent does not control. Origination is the half
        // suspension revokes.
        if originating && rng.chance(self.p.rate) {
            let peers = view.counterparties();
            if let Some(&other) = rng.pick(&peers) {
                let amount = rng.amount_minor(self.p.mean_amount_minor);
                let term = self.term(rng);
                let arb = if rng.chance(self.p.arb_share) { self.panel(view, other, amount) } else { None };
                let (creditor, debtor) = if rng.chance(self.p.lend_share) { (me, other) } else { (other, me) };
                // As the creditor it asks itself what it would ask of anybody
                // else's request, before it proposes the trade.
                let proposes = creditor != me || self.takes_uncovered(view, Some(debtor), amount, term, rng);
                if proposes && arb.is_none() && rng.chance(self.p.sell_share) {
                    out.push(Intent::Sell {
                        seller: AgentRef::Member(creditor),
                        buyer: AgentRef::Member(debtor),
                        amount_minor: amount,
                        term,
                    });
                } else if proposes {
                    out.push(Intent::Lend {
                        creditor: AgentRef::Member(creditor),
                        debtor: AgentRef::Member(debtor),
                        amount_minor: amount,
                        term,
                        arb,
                    });
                }
            }
        }

        // **A newcomer, brought in.** The same transition a farm uses and the
        // same price — one seat unit of this member's reach, held for as long
        // as the row exists — asked of an ordinary community, so that a
        // ceiling which refused honest onboarding below its own limit would
        // show up here rather than nowhere.
        if originating && rng.chance(self.p.greet) {
            self.greeted += 1;
            out.push(Intent::Lend {
                creditor: AgentRef::Member(me),
                debtor: AgentRef::Fresh { owner: self.agent, n: self.greeted },
                amount_minor: self.p.greet_amount_minor,
                term: self.term(rng),
                arb: None,
            });
        }

        // The fat finger. See `Params::junk_rate`.
        if originating && rng.chance(self.p.junk_rate) {
            let peers = view.counterparties();
            if let Some(&other) = rng.pick(&peers) {
                out.push(Intent::Lend {
                    creditor: AgentRef::Member(me),
                    debtor: AgentRef::Member(other),
                    amount_minor: rng.amount_minor(self.p.mean_amount_minor),
                    term: view.min_term().saturating_sub(1),
                    arb: None,
                });
            }
        }
        out
    }

    fn consents(&mut self, view: &AgentView, ask: &Ask, rng: &mut Rng) -> bool {
        // **The wallet's rule, over the figures a view serves**: a purchase
        // the buyer's capacity covers whole is signed (`covered_whole`); one
        // that would leave this seller an IOU is the member's to judge, and
        // declined at or above `WALLET_REJECT` over the kernel's score, fed
        // the member's backing (`AgentView::risk` says why backing, and why
        // the wallet's TypeScript port is a second implementation of the
        // formula rather than this call). The member reading a held IOU takes
        // it at once from a buyer scoring at or below `WALLET_ACCEPT`, and
        // otherwise as a newcomer's. The wallet's one guard, as `decideBand`
        // states it: a COLD START — nobody has backed them and no default
        // stands against them — scores 1.0 exactly as a member at their
        // ceiling does, so it is HELD for a human rather than declined. A
        // member who has a record is declined on it.
        let carry = |view: &AgentView, id: MemberId, rng: &mut Rng| -> bool {
            let r = view.risk(id);
            if r <= k::WALLET_ACCEPT {
                true
            } else if r >= k::WALLET_REJECT {
                let dust = view.st.params.dust_minor();
                let cold =
                    view.backing_minor(id) == 0 && view.st.members.get(&id).is_some_and(|m| m.rep.open_default <= dust);
                cold && rng.chance(self.p.carry_newcomer)
            } else {
                rng.chance(self.p.carry_newcomer)
            }
        };
        match ask.role {
            // Discharge in every form: yes, always. A creditor asked to
            // countersign the payment they are owed has nothing to weigh —
            // and a repayment that does not net is this creditor buying, with
            // negative debt it holds or credit it means to pay.
            Role::Creditor if matches!(ask.intent, Intent::Repay { .. } | Intent::Extend { .. }) => {
                !self.in_season(view)
            }
            Role::Creditor => match &ask.intent {
                Intent::Lend { debtor, amount_minor, term, .. } => match crate::intent::party(view.st, debtor) {
                    Party::Member(id) => {
                        Self::covered_whole(view, id, *amount_minor, *term)
                            || (carry(view, id, rng) && self.takes_uncovered(view, Some(id), *amount_minor, *term, rng))
                    }
                    // A newcomer whose first trade seats them: the cold start,
                    // held for a human, and none of it covered.
                    Party::Key(_) => {
                        rng.chance(self.p.carry_newcomer) && self.takes_uncovered(view, None, *amount_minor, *term, rng)
                    }
                },
                _ => false,
            },
            // Taking on debt it means to pay — and none in a bad season, or it
            // would go on buying what it cannot pay for.
            Role::Debtor | Role::Buyer => !self.in_season(view),
            // A sale leaves the seller holding what the buyer's balance and
            // cover do not pay as an IOU, so it is the creditor's question one
            // step over. A buyer paying from its balance is no credit at all.
            Role::Seller if self.in_season(view) => false,
            Role::Seller => match &ask.intent {
                Intent::Sell { seller, buyer, amount_minor, term } => {
                    // What the seller owes the buyer by IOU nets first and is
                    // no credit at all; the claim is what is left.
                    let seller = crate::intent::party(view.st, seller);
                    let booked = match (seller, crate::intent::party(view.st, buyer)) {
                        (Party::Member(s), Party::Member(b)) => {
                            let owed: u64 = view
                                .debts_of(s)
                                .into_iter()
                                .filter_map(|c| view.st.contracts.get(&c))
                                .filter(|c| c.creditor == b)
                                .map(|c| c.creditor_part())
                                .sum();
                            amount_minor.saturating_sub(owed)
                        }
                        _ => *amount_minor,
                    };
                    match crate::intent::party(view.st, buyer) {
                        Party::Member(id) => {
                            Self::covered_whole(view, id, booked, *term)
                                || (carry(view, id, rng) && self.takes_uncovered(view, Some(id), booked, *term, rng))
                        }
                        Party::Key(_) => {
                            rng.chance(self.p.carry_newcomer) && self.takes_uncovered(view, None, booked, *term, rng)
                        }
                    }
                }
                _ => false,
            },
            // Stopping a theft costs nothing and is what a guardian is for.
            Role::Guardian => true,
        }
    }

    fn observe(&mut self, view: &AgentView, log: &[crate::intent::AgentLog]) {
        // Every seat it controls, greeted rows included: what they owe is
        // this agent's to pay, so a default on one is this agent's default.
        let (epoch, term) = (view.epoch(), view.min_term());
        for &seat in view.seats() {
            for cid in view.debts_of(seat) {
                if view.st.contracts.get(&cid).is_some_and(|c| c.status == ContractStatus::Expired) {
                    let own = seat == self.me;
                    let since = match self.expired_since.get(&cid) {
                        Some(&since) => since,
                        None => {
                            self.expired_since.insert(cid, epoch);
                            self.own_fell += u64::from(own);
                            epoch
                        }
                    };
                    if epoch >= since + term && self.stuck.insert(cid) {
                        self.own_stuck += u64::from(own);
                    }
                }
            }
        }
        for cid in view.claims_of(self.me) {
            if view.st.contracts.get(&cid).is_some_and(|c| c.covered) {
                self.covered_as_creditor = true;
            }
        }
        self.settled = log
            .iter()
            .filter(|l| {
                l.outcome == crate::intent::Outcome::Applied
                    && matches!(l.intent, Intent::Repay { .. } | Intent::Sell { .. })
            })
            .count() as u64;
    }

    /// **What one honest trader can be held to on its own**: it discharged
    /// everything it owed, on every seat it controls, before the sweep could
    /// expire it.
    ///
    /// The other half of the sentence — that the community WORKS — is a
    /// population reading and is pinned where it belongs, in the `honest`
    /// corpus entry: zero `expired_rows` and a positive `covered_minor` over
    /// the whole run. Asking one agent for it makes the probe a statement
    /// about who that agent happened to be drawn against, which in a mixed
    /// population is mostly somebody else's archetype.
    /// **It pays everything it owes, within a term of its day.** A day's
    /// buyers may not carry all of a debt falling due, and nothing but a sale
    /// pays a debt down — a leg owed back to the levy has no creditor to net
    /// with in kind — so a row can fall due unpaid; what the probe holds it
    /// to is that none is left unpaid for a whole term.
    fn probe(&self) -> Probe {
        Probe {
            what: "it pays every obligation it owes, none left unpaid for a term",
            reached: self.stuck.is_empty(),
            detail: format!(
                "{} discharges applied, {} of its own rows fell due unpaid, {} of them for a term, covered as creditor: {}",
                self.settled,
                self.expired_since.len(),
                self.stuck.len(),
                self.covered_as_creditor
            ),
        }
    }

    /// The probe's counts, every seat it controls and its own apart, for a
    /// reading over every honest agent rather than the one the report names.
    fn tallies(&self) -> Vec<(&'static str, u64)> {
        vec![
            ("fell due", self.expired_since.len() as u64),
            ("fell due, own", self.own_fell),
            ("a term", self.stuck.len() as u64),
            ("a term, own", self.own_stuck),
        ]
    }
}
