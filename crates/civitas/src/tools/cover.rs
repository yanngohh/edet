//! The cover a purchase carries, split into who stands for what, and the risk a row of the ledger is read at.

use serde_json::Value;

use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::{ContractStatus, Key, MemberId, MemberStatus, Owed, ParamKey, Party};

use crate::acts::Ask;
use crate::fmt_minor;
use crate::world::World;

/// **How a sale would be paid, in minor units**: first what the seller's
/// IOUs to the buyer net, then the buyer's balance, then as far as the
/// buyer's capacity carries, and the rest an IOU the seller carries alone. A
/// member's balance and capacity are read through `figure`, as whoever is
/// asking may see them; a buyer with no account is covered by the member that
/// invites it, as far as that member may confer (`sale::guarantee`), and a
/// buyer with no cover of its own whose first purchase a member stands behind
/// is covered by that member, up to the seating (`stood_reach`). Nothing is
/// covered past the cover horizon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Split {
    pub netted: u64,
    pub balance: u64,
    pub covered: u64,
    pub iou: u64,
}

/// **What a dry run of a waiting sale books**, in minor units: what the
/// community covers and what is left as an IOU, on the row the sale opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Booked {
    pub covered: u64,
    pub uncovered: u64,
}

/// **What a dry run of a waiting sale books, as a party's wallet is served
/// it** (`ui/wallet` `Requests.svelte::checkPending`, the node's
/// `serve::views::dry_run::booked`): the envelope applied on a copy of the
/// ledger as the keys that have signed it and the viewer's own, and the row
/// it opens read for what the community covers and what is left as an IOU.
/// `None` where the viewer is no party to it, where the dry run is refused
/// (a signature still to come among the reasons), and where the sale opens
/// no row: the balance pays it whole, or it only nets. The wallet then shows
/// the bounds.
pub fn booked(world: &World, viewer: Option<MemberId>, digest: &[u8; 32]) -> Option<Booked> {
    let st = world.st();
    let me = viewer?;
    let (awaiting, mine) = world.pool.for_party(st, Party::Member(me));
    let entry = awaiting.into_iter().chain(mine).find(|(d, _)| d == digest).map(|(_, e)| e)?;
    if !matches!(entry.tx, Tx::Sale { .. }) {
        return None;
    }
    let mut signers: Vec<Key> = entry.sigs.keys().copied().collect();
    signers.extend(st.members.get(&me)?.keys.iter().copied());
    signers.sort_by_key(|k| st.member_of_key(k).unwrap_or(MemberId::MAX));
    signers.dedup();
    let mut copy = st.clone();
    let now = copy.last_begin_secs;
    let first = copy.next_contract;
    edet_state::apply(&mut copy, entry.tx.clone(), *digest, entry.not_after_epoch, &signers, now).ok()?;
    let row = copy
        .contracts
        .range(first..)
        .map(|(_, c)| c)
        .find(|c| c.owed == Owed::Purchase && c.debtor != c.creditor)?;
    Some(Booked { covered: row.original.saturating_sub(row.uncovered), uncovered: row.uncovered })
}

/// **How a trade would be paid**, as the wallet's payment line says it beside
/// a request before anybody signs (`components/TradeTerms.svelte`,
/// `PaymentLine.svelte`, `trade.ts::paymentLine`), to whichever side reads
/// it: first what the seller's IOUs to the buyer net, then the buyer's
/// negative debt, then as far as the community covers the buyer, and the rest
/// an IOU the seller holds alone. Its buyer reads its own figures
/// (`buyer_line`); its seller reads the buyer's as served, rounded up where
/// amounts are sealed, so the cover is "up to" and the IOU "at most"
/// (`seller_line`). **Where a dry run of the waiting envelope served this
/// party what it books (`booked`), the cover and the IOU are those figures,
/// exact, and the balance's part follows**: told only the bounds, probe 22's
/// cooperative read "paid up to 2048.00 from the buyer's balance, then up to
/// 24.82 covered by the community" as a purchase paid in full, signed
/// 2,072.82, and was left 854.81 as an IOU it carried alone. Nothing is
/// covered past the cover horizon, and the cover costs nobody anything: the
/// seller is paid it whole. Read when the offer is looked at, since balances
/// and capacity move. With or without an account.
pub fn cover_line(world: &World, person: usize, tx: &Value, booked: Option<Booked>) -> Option<String> {
    let st = world.st();
    let viewer = world.persons[person].member;
    let body = tx.get("Sale")?;
    let (debtor, creditor) = (body.get("buyer")?, body.get("seller")?);
    let amount = State::to_minor(body.get("amount")?.as_f64()?);
    let term = body.get("maturity_epochs")?.as_u64()?;
    let member = |p: &Value| p.get("Member").and_then(Value::as_u64);
    let served = |id: u64, field: &str| {
        edet_view::disclose::member(st, id, viewer)
            .get(field)
            .and_then(Value::as_f64)
            .map_or(0, State::to_minor)
    };
    let Split { netted, balance, covered, iou } = split(st, member(creditor), member(debtor), amount, term, &served);
    // A sale that only nets is described as the seller paying the buyer
    // back (`World::sale_to_reader`), and has no payment to split.
    let only_nets = match (member(creditor), member(debtor)) {
        (Some(s), Some(b)) => nets_entirely(st, s, b, amount),
        _ => false,
    };
    if balance + covered + iou == 0 || only_nets {
        return None;
    }
    let horizon = st.params.cover_horizon_epochs();
    let rest = amount.saturating_sub(netted);
    let party = |p: &Value| serde_json::from_value::<Party>(p.clone()).ok();
    let name = |p: Option<Party>, or: &str| p.map_or(or.to_string(), |p| world.party_name(&p));
    if party(debtor).is_some_and(|b| b == world.persons[person].party()) {
        let exact = booked.map(|b| {
            let covered = b.covered.min(rest);
            let iou = b.uncovered.min(rest - covered);
            (rest - covered - iou, covered, iou)
        });
        let (balance, covered, iou) = exact.unwrap_or((balance, covered, iou));
        let seller = name(party(creditor), "the seller");
        // What the wallet cannot read for the buyer it does not say as a
        // figure (`trade.ts::paymentLine`): the standing of the member that
        // stands behind a first purchase, and the inviter's. A member buyer
        // is always served its own capacity (`disclose::member`).
        let unknown = if exact.is_some() || term > horizon {
            None
        } else if let Some((by, up_to)) = member(debtor)
            .filter(|&id| served(id, "capacity") == 0)
            .and_then(|id| stood_behind(st, id))
        {
            Some(Unknown::Stood { by, up_to })
        } else if member(debtor).is_none() && member(creditor).is_some() {
            Some(Unknown::Invited)
        } else {
            None
        };
        return Some(buyer_line(&seller, netted, rest, balance, covered, iou, unknown, term, horizon));
    }
    let sale = Sale { seller: member(creditor), buyer: member(debtor), netted, rest, term };
    let line = sale.as_seller_reads(st, viewer, booked);
    let buyer = name(party(debtor), "the buyer");
    let named = |id: MemberId| world.party_name(&Party::Member(id));
    Some(seller_line(st, viewer, &sale, &line, &buyer, &named))
}

/// **A sale as its seller's line reads it**: who sells and buys, what it nets
/// first and the rest, and its term, in minor units.
struct Sale {
    seller: Option<MemberId>,
    buyer: Option<MemberId>,
    netted: u64,
    rest: u64,
    term: u64,
}

/// **The parts of a sale as its seller reads them** (`trade.ts::PaymentLine`),
/// in minor units: `None` where the reader cannot know the figure.
struct SellerLine {
    /// What the buyer's negative debt pays, as served: unknown where it is
    /// not served.
    from_balance: Option<u64>,
    /// The cover and the IOU: unknown where the cover's reach is.
    covered: Option<u64>,
    iou: Option<u64>,
    /// Whether the figures are bounds rather than the figures themselves.
    bounds: bool,
    /// Whether the cover stands on a member's standing: the seller's own on
    /// its invitation, or the member's that stands behind the buyer's first
    /// purchase.
    guaranteed: bool,
    /// That member, and the most it covers as this reader is served it.
    stood: Option<(MemberId, u64)>,
}

impl Sale {
    /// **How a sale's seller's wallet reads it** (`trade.ts::paymentLine`,
    /// on the figures `TradeTerms.svelte` passes it): the buyer's negative
    /// debt and capacity as served to `viewer`, rounded up where amounts are
    /// sealed, so what is certain is half the served figure; a key's first
    /// purchase on the seller's invitation on the seller's own reach
    /// (`guarantee_reach`), which only the seller reads; a first purchase a
    /// member stands behind on that member's, which only that member reads;
    /// and a dry run's own figures, where it served them, in place of every
    /// bound.
    fn as_seller_reads(&self, st: &State, viewer: Option<MemberId>, booked: Option<Booked>) -> SellerLine {
        let row = |id: MemberId| edet_view::disclose::member(st, id, viewer);
        let minor = |v: &Value| v.as_f64().map(State::to_minor);
        let rest = self.rest;
        let covers = self.term > 0 && self.term <= st.params.cover_horizon_epochs();
        let guarantor = self.buyer.is_none() && self.seller.is_some();
        // A key buyer holds no negative debt (`TradeTerms.svelte::buyerBalance`).
        let balance = match self.buyer {
            None => Some(0),
            Some(b) => minor(&row(b)["balance"]),
        };
        let rounded = self
            .buyer
            .and_then(|b| st.members.get(&b))
            .is_some_and(|m| st.params.seal_amounts >= 0.5 && !edet_view::disclose::full_access(st, m, viewer));
        let capacity = match self.buyer {
            None => self.seller.filter(|&s| viewer == Some(s)).map(|s| guarantee_reach(st, s)),
            Some(b) => minor(&row(b)["capacity"]),
        };
        // The window on the buyer is served to an account only, and stands
        // only while the buyer has no capacity of its own.
        let stood = match (viewer, self.buyer) {
            (Some(_), Some(b)) if capacity.is_none_or(|c| c == 0) => {
                stood_behind(st, b).and_then(|(by, _)| minor(&row(b)["stood"]["up_to"]).map(|up_to| (by, up_to)))
            }
            _ => None,
        };
        let from_balance = balance.map(|x| x.min(rest));
        let certain = match (balance, rounded) {
            (None, _) => 0,
            (Some(x), true) => x / 2,
            (Some(x), false) => x,
        };
        let left = rest - rest.min(certain);
        let line = |covered: Option<u64>, iou: Option<u64>| SellerLine {
            from_balance,
            covered,
            iou,
            bounds: balance.is_none() || rounded,
            guaranteed: guarantor || stood.is_some(),
            stood,
        };
        if let Some(b) = booked.filter(|_| self.term > 0) {
            let covered = b.covered.min(rest);
            let iou = b.uncovered.min(rest - covered);
            return SellerLine {
                from_balance: Some(rest - covered - iou),
                bounds: false,
                ..line(Some(covered), Some(iou))
            };
        }
        if self.term == 0 || left <= st.params.dust_minor() {
            return line(Some(0), Some(0));
        }
        match (stood, capacity) {
            (Some(_), _) if !covers => line(Some(0), Some(left)),
            (Some((by, up_to)), _) if viewer == Some(by) => {
                let covered = up_to.min(guarantee_reach(st, by)).min(left);
                line(Some(covered), Some(left - covered))
            }
            (Some(_), _) => line(None, None),
            (None, Some(capacity)) => {
                let capacity = if covers { capacity } else { 0 };
                let known = if rounded { capacity / 2 } else { capacity };
                line(Some(capacity.min(left)), Some(left - known.min(left)))
            }
            (None, None) if covers => line(None, None),
            (None, None) => line(Some(0), Some(left)),
        }
    }
}

/// **How a sale is paid, as its seller's wallet says it**, sentence by
/// sentence in the order the wallet's payment line shows them
/// (`PaymentLine.svelte`, direction `sell`; `payment.netsSell`,
/// `balanceUnknown`, `balanceSell`, `noTerm`, `beyondHorizon`,
/// `coverStoodSellUnknown`, `coverGuaranteeSellUnknown`, `coverUnknownSell`,
/// `coveredSellStood`, `coveredSellGuarantee`, `coveredSellUpTo`,
/// `coveredSell`, `soldLastTerm`, `soldNothingLastTerm`, `behindOverSales`,
/// `iouSellAtMost`, `iouSell`, `paidInFull`), the last without its full stop,
/// which the line it is set in gives. What its receipt pays first is said
/// apart (`pays_first`).
fn seller_line(
    st: &State,
    viewer: Option<MemberId>,
    sale: &Sale,
    line: &SellerLine,
    buyer: &str,
    named: &dyn Fn(MemberId) -> String,
) -> String {
    let mut said = Vec::new();
    if sale.netted > 0 {
        said.push(format!("{} pays down what you owe {buyer}, earliest due first.", fmt_minor(sale.netted)));
    }
    if sale.rest > 0 {
        match line.from_balance {
            None => said.push(format!(
                "The rest, {}, comes first from {buyer}'s negative debt, as far as it reaches; this screen does not \
                 show their negative debt.",
                fmt_minor(sale.rest)
            )),
            Some(0) => {}
            Some(x) => said.push(format!("{} from {buyer}'s negative debt.", fmt_minor(x))),
        }
        let horizon = st.params.cover_horizon_epochs();
        if sale.term == 0 {
            said.push(
                "It has no due date, so it books nothing: the ledger refuses it unless what the seller owes the buyer \
                 and the buyer's negative debt pay it in full."
                    .to_string(),
            );
        } else {
            if sale.term > horizon {
                said.push(format!(
                    "It falls due past the {horizon} days the community covers, so the community covers none of it."
                ));
            }
            match (line.covered, line.iou) {
                (Some(covered), Some(iou)) => {
                    if covered > 0 {
                        said.push(covered_sell(line, viewer, buyer, covered, named));
                        if let Some(sales) = against_sales(st, viewer, sale, line, covered) {
                            said.push(sales);
                        }
                    }
                    said.push(match iou {
                        0 => "Nothing is left to you as an IOU: you are paid in full when it is signed.".to_string(),
                        i if line.bounds => format!(
                            "At most {} is left as an IOU you hold on {buyer}: paid from what they are paid later, \
                             and yours alone if they never are.",
                            fmt_minor(i)
                        ),
                        i => format!(
                            "{} is left as an IOU you hold on {buyer}: paid from what they are paid later, and yours \
                             alone if they never are.",
                            fmt_minor(i)
                        ),
                    });
                }
                _ => said.push(match line.stood {
                    Some((by, up_to)) => {
                        let member = named(by);
                        format!(
                            "What their negative debt leaves is covered by the community as far as {member}'s standing \
                             reaches, up to {}, since {member} stands behind {buyer}'s first purchase, and left to you \
                             as an IOU beyond it; how far it reaches is not known yet.",
                            fmt_minor(up_to)
                        )
                    }
                    None if line.guaranteed => format!(
                        "{} is covered by the community as far as your standing reaches, and left to you as an IOU \
                         beyond it; how far it reaches is not known yet. If {buyer} never pays, you owe the community \
                         what it covered and they then owe it to you.",
                        fmt_minor(sale.rest)
                    ),
                    None => format!(
                        "What their negative debt leaves is covered by the community as far as {buyer}'s capacity \
                         reaches, and left to you as an IOU beyond it; their capacity is not known yet."
                    ),
                }),
            }
        }
    }
    let mut line = said.join(" ");
    if line.ends_with('.') {
        line.pop();
    }
    line
}

/// The seller's sentence for what the community covers (`PaymentLine.svelte`,
/// `payment.coveredSell*`): on the standing of the member behind the buyer's
/// first purchase, where that is not the reader; on the reader's own, where
/// it stands behind it; up to the figure where it is a bound.
fn covered_sell(
    line: &SellerLine,
    viewer: Option<MemberId>,
    buyer: &str,
    covered: u64,
    named: &dyn Fn(MemberId) -> String,
) -> String {
    let c = fmt_minor(covered);
    match line.stood {
        Some((by, _)) if viewer != Some(by) => {
            let member = named(by);
            format!(
                "{c} covered by the community on {member}'s standing and paid to you now: {buyer} owes it to the \
                 community, not to you, and if they do not pay it, {member} owes it, not you."
            )
        }
        _ if line.guaranteed => format!(
            "{c} covered by the community on your standing and paid to you now: {buyer} owes it to the community, not \
             to you. You stand behind it with two terms of your sales: if they do not pay by its date, you owe the \
             community what it covered two terms later, and they then owe it to you; paying it earns them standing."
        ),
        _ if line.bounds => {
            format!(
                "Up to {c} covered by the community and paid to you now: {buyer} owes it to the community, not to you."
            )
        }
        _ => format!("{c} covered by the community and paid to you now: {buyer} owes it to the community, not to you."),
    }
}

/// **A newcomer's first purchase the seller stands behind, against its own
/// sales** (`TradeTerms.svelte::sales`, `sales.ts::guaranteeAgainstSales`):
/// what it sold in the last term, and, where what it would stand behind with
/// this cover is more than `LEG_TERMS` terms of that, that figure. Nothing
/// before the chain has run a term whole, nor to anybody but the seller.
fn against_sales(st: &State, viewer: Option<MemberId>, sale: &Sale, line: &SellerLine, covered: u64) -> Option<String> {
    let me = viewer.filter(|&me| sale.seller == Some(me))?;
    let stands = sale.buyer.is_none() || line.stood.is_some_and(|(by, _)| by == me);
    if !(stands && line.guaranteed && st.last_term_ran()) {
        return None;
    }
    let sold = st.sold_minor(me).0;
    let behind = covered
        + st.contracts
            .values()
            .filter(|c| c.guarantor == Some(me) && c.status == ContractStatus::Active)
            .map(|c| c.outstanding.saturating_sub(c.uncovered))
            .sum::<u64>();
    let mut said = match sold {
        0 => "You sold nothing in the last term.".to_string(),
        s => format!("You sold {} in the last term.", fmt_minor(s)),
    };
    if behind > edet_kernel::constants::LEG_TERMS * sold {
        said.push_str(&format!(
            " With this you would stand behind {}, more than two terms of those sales.",
            fmt_minor(behind)
        ));
    }
    Some(said)
}

/// The cover a buyer's wallet cannot read as a figure (`trade.ts::paymentLine`).
#[derive(Clone, Copy)]
enum Unknown {
    /// A first purchase member `by` stands behind, up to `up_to`: only `by`
    /// reads what it may confer.
    Stood { by: MemberId, up_to: u64 },
    /// A first purchase on the seller's invitation: only the seller reads
    /// what it may confer.
    Invited,
}

/// **How a purchase is paid, as its buyer's wallet says it**, sentence by
/// sentence in the order the wallet's payment line shows them
/// (`PaymentLine.svelte`, direction `buy`; `payment.netsBuy`, `balanceBuy`,
/// `noTerm`, `beyondHorizon`, `coverStoodBuy`, `coverGuaranteeBuy`,
/// `coveredBuy`, `iouBuy`), the last without its full stop, which the line it
/// is set in gives. `rest` is what is left once it nets.
#[allow(clippy::too_many_arguments)]
fn buyer_line(
    seller: &str,
    netted: u64,
    rest: u64,
    balance: u64,
    covered: u64,
    iou: u64,
    unknown: Option<Unknown>,
    term: u64,
    horizon: u64,
) -> String {
    let mut said = Vec::new();
    if netted > 0 {
        said.push(format!("{} pays down what {seller} owes you, earliest due first.", fmt_minor(netted)));
    }
    if balance > 0 {
        said.push(format!("{} from your negative debt, its newest part first.", fmt_minor(balance)));
    }
    if term == 0 {
        said.push(
            "It has no due date, so it books nothing: the ledger refuses it unless what the seller owes the buyer \
             and the buyer's negative debt pay it in full."
                .to_string(),
        );
    } else {
        if term > horizon {
            said.push(format!(
                "It falls due past the {horizon} days the community covers, so the community covers none of it."
            ));
        }
        match unknown {
            Some(Unknown::Stood { by, up_to }) => said.push(format!(
                "What your negative debt leaves is covered by the community as far as member {by}'s standing \
                 reaches, up to {}, since member {by} stands behind your first purchase, and owed to {seller} as an \
                 IOU beyond it. If you do not pay, member {by} owes the community what it covered and you then owe \
                 it to them.",
                fmt_minor(up_to)
            )),
            Some(Unknown::Invited) => said.push(format!(
                "{} is covered by the community as far as {seller}'s standing reaches, and owed to {seller} as an \
                 IOU beyond it. If you do not pay, they owe the community what it covered and you then owe it to \
                 them.",
                fmt_minor(rest)
            )),
            None => {
                if covered > 0 {
                    said.push(format!(
                        "{} covered by the community: a debt of yours to the community, which whatever you are paid \
                         next pays down.",
                        fmt_minor(covered)
                    ));
                }
                if iou > 0 {
                    said.push(format!(
                        "{} as an IOU {seller} holds on you: nobody covers it, and whatever you are paid later pays \
                         it down, your earliest-due debts first.",
                        fmt_minor(iou)
                    ));
                }
            }
        }
    }
    let mut line = said.join(" ");
    if line.ends_with('.') {
        line.pop();
    }
    line
}

/// **Whether a sale only pays down what its seller owes its buyer**, as the
/// wallet reads it beside a request (`repay.ts::netsEntirely`): something
/// owed in kind (`split`), and nothing past dust left once it is netted. It
/// moves no balance and books nothing, and the wallet says it as the seller
/// paying the buyer back (`txSummary.ts`, `txkind.repayToYou`).
pub fn nets_entirely(st: &State, seller: MemberId, buyer: MemberId, amount: u64) -> bool {
    let owed = owed_in_kind(st, seller, buyer);
    let dust = st.params.dust_minor();
    owed > 0 && amount > dust && amount.saturating_sub(owed) <= dust
}

/// What `debtor` owes `creditor` in kind in all, which a sale between them
/// nets first (`in_kind_owed`).
fn owed_in_kind(st: &State, debtor: MemberId, creditor: MemberId) -> u64 {
    in_kind_owed(st, debtor, creditor).iter().map(|&(_, reach, _)| reach).sum()
}

/// **What a seller's receipt pays first, as its wallet shows it beside the
/// request** (`TradeTerms.svelte`, `due.ts::receiptPaysFirst`,
/// `PaymentLine.svelte`): every unit a seller is paid goes to its own debts,
/// earliest due first (`sale::receive`), so a sale offered to a seller in
/// default is also how its default is paid. Told only how the buyer would
/// pay, probe 27's haulier, 680.86 in default, declined a sale of 1,034.23
/// whose 619.03 from the buyer's balance and cover would have paid most of
/// it; its buyer was short of cash, and the sale did not happen at all.
///
/// Said only to the seller, and only where it is paid something. The figures
/// are exact where the wallet's are: a dry run's `booked`, or a reading
/// whose amounts are not sealed, or a sealed one whose certain half leaves no
/// IOU (`trade.ts::paymentLine`). Otherwise, or where the seller lists
/// beneficiaries, whose shares come out of what it is paid, it is told only
/// that what it is paid pays what it owes first.
pub fn pays_first(world: &World, viewer: Option<MemberId>, tx: &Value, booked: Option<Booked>) -> Option<String> {
    let st = world.st();
    let me = viewer?;
    let body = tx.get("Sale")?;
    let member = |p: &Value| p.get("Member").and_then(Value::as_u64);
    if member(body.get("seller")?) != Some(me) {
        return None;
    }
    let buyer = member(body.get("buyer")?);
    let amount = State::to_minor(body.get("amount")?.as_f64()?);
    let term = body.get("maturity_epochs")?.as_u64()?;
    let (netted, received) = received(st, me, buyer, amount, term, booked)?;
    let mut rows: Vec<&edet_state::types::Contract> = st
        .contracts
        .values()
        .map(|c| &**c)
        .filter(|c| c.debtor == me && c.outstanding > 0)
        .filter(|c| matches!(c.status, ContractStatus::Active | ContractStatus::Expired))
        .collect();
    rows.sort_by_key(|c| (c.maturity_epoch, c.id));
    if received == Some(0) || rows.is_empty() {
        return None;
    }
    let lists = st.members.get(&me).is_some_and(|m| !m.beneficiaries.is_empty());
    let Some(received) = received.filter(|_| !lists) else {
        return Some(
            "What you are paid first pays what you owe, earliest due first; only what is left is yours.".into(),
        );
    };
    // What the sale nets off the seller's IOUs to its buyer, earliest due
    // first, before the receipt walks anything (`due.ts::netOff`).
    let mut to_net = netted;
    let mut left = received;
    let mut paid: Vec<(&str, u64)> = Vec::new();
    let mut pay = |kind: &'static str, minor: u64| {
        if minor == 0 {
            return;
        }
        match paid.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, x)) => *x += minor,
            None => paid.push((kind, minor)),
        }
    };
    for c in rows {
        let leg = c.creditor == c.debtor;
        let off = match buyer {
            Some(b) if c.creditor == b && !leg => {
                let take = to_net.min(edet_state::in_kind_part(st, c));
                to_net -= take;
                take
            }
            _ => 0,
        };
        let creditor = c.creditor_part().saturating_sub(off);
        let lent = if leg { left.min(creditor) } else { 0 };
        left -= lent;
        let community = left.min(c.community_part());
        left -= community;
        let to_creditor = if leg { 0 } else { left.min(creditor) };
        left -= to_creditor;
        if leg {
            pay("lent", lent);
            pay("leg", community);
        } else if c.status == ContractStatus::Expired {
            pay("default", community + to_creditor);
        } else {
            pay("debt", community + to_creditor);
        }
    }
    if paid.is_empty() {
        return None;
    }
    let parts: Vec<String> = paid
        .iter()
        .enumerate()
        .map(|(i, &(kind, minor))| {
            let a = fmt_minor(minor);
            match kind {
                "lent" => format!("{a} back to the members who lent your share of a default you stood behind"),
                "leg" => format!("{a} to your share of a default you stood behind, owed to the community"),
                "default" => format!("{a} to your default"),
                _ if i > 0 => format!("{a} to your other debts"),
                _ => format!("{a} to your debts"),
            }
        })
        .collect();
    let rest = match left {
        0 => "nothing is left to you".to_string(),
        x => format!("{} is left to you, as negative debt", fmt_minor(x)),
    };
    Some(format!("What you are paid first pays what you owe, earliest due first: {}; {rest}.", parts.join(", ")))
}

/// **What a seller is paid now, in minor units, as its wallet reads the
/// line** (`TradeTerms.svelte::received`, `trade.ts::paymentLine`): what the
/// sale nets first, and the price less that and the IOU, exactly, or `None`
/// where only a bound is known. The IOU is a dry run's (`booked`); else the
/// split's on the figures as served, which is exact where they are not
/// sealed for this reader (`disclose::full_access`, as `dealings` reads a
/// default); else none where the half of a sealed figure that is certain
/// (`paymentLine`'s `balanceKnown`, `capacityKnown`) leaves no IOU. Unknown
/// where the cover is: a capacity this reader is not served, or a first
/// purchase another member stands behind, whose reach only that member
/// reads. `None` where nothing is left past the netting.
fn received(
    st: &State,
    me: MemberId,
    buyer: Option<MemberId>,
    amount: u64,
    term: u64,
    booked: Option<Booked>,
) -> Option<(u64, Option<u64>)> {
    let served =
        |id: u64, field: &str| edet_view::disclose::member(st, id, Some(me)).get(field).and_then(Value::as_f64);
    let figure = |id: u64, field: &str| served(id, field).map_or(0, State::to_minor);
    let netted = split(st, Some(me), buyer, amount, term, &figure).netted;
    let rest = amount - netted;
    if rest == 0 {
        return None;
    }
    if let Some(b) = booked {
        let covered = b.covered.min(rest);
        return Some((netted, Some(rest - b.uncovered.min(rest - covered))));
    }
    let covers = term > 0 && term <= st.params.cover_horizon_epochs();
    // A key's first purchase on the seller's invitation reads the seller's
    // own reach (`guarantee_reach`), and nothing of it is sealed.
    let (rounded, bounds) = match buyer {
        None => (false, false),
        Some(id) => {
            let m = st.members.get(&id)?;
            let stands = figure(id, "capacity") == 0 && stood_reach(st, id).is_some();
            let by = m.seat.as_ref().and_then(|s| s.stood.as_ref()).map(|s| s.by);
            if covers && if stands { by != Some(me) } else { served(id, "capacity").is_none() } {
                return Some((netted, None));
            }
            let rounded = st.params.seal_amounts >= 0.5 && !edet_view::disclose::full_access(st, m, Some(me));
            (rounded, rounded || served(id, "balance").is_none())
        }
    };
    let certain = |id: u64, field: &str| match rounded {
        true => figure(id, field) / 2,
        false => figure(id, field),
    };
    let s = split(st, Some(me), buyer, amount, term, &certain);
    // A sale with no term books nothing, and a remainder at or below dust
    // books nothing either: neither leaves an IOU (`paymentLine`).
    let iou = match term == 0 || rest - s.balance <= st.params.dust_minor() {
        true => 0,
        false => s.iou,
    };
    Some((netted, (!bounds || iou == 0).then_some(rest - iou)))
}

pub fn split(
    st: &State,
    seller: Option<MemberId>,
    buyer: Option<MemberId>,
    amount: u64,
    term: u64,
    figure: &dyn Fn(MemberId, &str) -> u64,
) -> Split {
    // What the buyer may take in kind, which on a defaulter's piece a seed
    // member holds is only what stands above the leg it owes
    // (`edet_state::in_kind_part`).
    let owed: u64 = match (seller, buyer) {
        (Some(s), Some(b)) => owed_in_kind(st, s, b),
        _ => 0,
    };
    let netted = owed.min(amount);
    let left = amount - netted;
    let balance = buyer.map_or(0, |id| figure(id, "balance")).min(left);
    let rest = left - balance;
    let horizon = st.params.cover_horizon_epochs();
    let capacity = match (buyer, seller) {
        (Some(id), _) if term > 0 && term <= horizon => match (figure(id, "capacity"), stood_reach(st, id)) {
            (0, Some(reach)) => reach,
            (own, _) => own,
        },
        (None, Some(inviter)) if term > 0 && term <= horizon => guarantee_reach(st, inviter),
        _ => 0,
    };
    let covered = capacity.min(rest);
    Split { netted, balance, covered, iou: rest - covered }
}

/// **What `debtor` owes `creditor` in kind, row by row**, in the order a
/// sale between them nets it (`sale::netting::nettable_rows`): earliest due
/// first, and on each row what a repayment in kind reaches
/// (`edet_state::in_kind_part`) — its IOU or carried piece, never its debt to
/// the community, nor what of a defaulted piece its holder still owes a share
/// for. `(contract, reach, due day)`.
pub fn in_kind_owed(st: &State, debtor: MemberId, creditor: MemberId) -> Vec<(u64, u64, u64)> {
    let mut rows: Vec<(u64, u64, u64)> = st
        .contracts
        .values()
        .filter(|c| c.debtor == debtor && c.creditor == creditor)
        .filter(|c| matches!(c.status, ContractStatus::Active | ContractStatus::Expired))
        .map(|c| (c.id, edet_state::in_kind_part(st, c), c.maturity_epoch))
        .filter(|&(_, reach, _)| reach > 0)
        .collect();
    rows.sort_by_key(|&(id, _, due)| (due, id));
    rows
}

/// **What the member standing behind a buyer's first purchase may cover of
/// it** (`Seat.stood`, `sale::stood_behind`): up to what it paid for the
/// seating, as far as its guarantee reaches (`guarantee_reach`), while the
/// window stands and the member is active. `None` where no window stands, so
/// the buyer's own capacity decides. Read off the ledger, as the
/// invitation's figure is (`split`).
pub fn stood_reach(st: &State, buyer: MemberId) -> Option<u64> {
    stood_behind(st, buyer).map(|(by, up_to)| up_to.min(guarantee_reach(st, by)))
}

/// **Who stands behind `buyer`'s first purchase, and up to what**, while
/// the window stands and that member is active (`stood_reach`).
fn stood_behind(st: &State, buyer: MemberId) -> Option<(MemberId, u64)> {
    let stood = st.members.get(&buyer)?.seat.as_ref()?.stood?;
    if st.epoch > stood.until || !st.members.get(&stood.by).is_some_and(|m| m.status == MemberStatus::Active) {
        return None;
    }
    Some((stood.by, stood.up_to))
}

/// **How far a guarantee from `member` reaches**: the ledger stakes the
/// purchase as far as φ of what the member may confer (`Params::stake_cap`),
/// never the conferrable whole; read whole, an inviter at φ ½ was told twice
/// the cover the ledger books, as the wallet was (`trade.ts::guaranteeReach`).
pub fn guarantee_reach(st: &State, member: MemberId) -> u64 {
    let conferrable = st.conferrable_minor(member);
    let phi = st.params.stake_fraction_bounded();
    if phi >= 1.0 {
        return conferrable;
    }
    (conferrable as f64 * phi).floor() as u64
}

pub(super) fn text(t: &str) -> Result<String, String> {
    if t.is_empty() {
        return Err("say something".into());
    }
    Ok(t.chars().take(4000).collect())
}

/// What the ledger would say to this ask today if every party it names signed:
/// the check a wallet runs for a party before it asks anybody.
pub fn preview(world: &World, ask: &Ask, required: &[Party]) -> Result<(), String> {
    let st = world.st();
    let Some(me) = required.first().and_then(|p| match p {
        Party::Member(id) => Some(*id),
        Party::Key(_) => None,
    }) else {
        return Err("no member to act".into());
    };
    let composed = world.compose(me, ask);
    let mut signers: Vec<edet_state::types::Key> = required
        .iter()
        .filter_map(|p| match p {
            Party::Member(id) => st.members.get(id).and_then(|m| m.keys.first()).copied(),
            Party::Key(k) => Some(*k),
        })
        .collect();
    signers.sort_by_key(|k| st.member_of_key(k).unwrap_or(MemberId::MAX));
    signers.dedup();
    let mut copy = st.clone();
    let now = copy.last_begin_secs;
    let id = edet_state::root::value_digest(b"civitas-preview");
    let not_after = copy.epoch + 1;
    edet_state::apply(&mut copy, composed.tx, id, not_after, &signers, now).map_err(|e| e.0.to_string())
}

/// The wallet's risk figure from a member row's served fields, to two
/// places; `None` where the row does not serve them to this viewer.
pub(super) fn row_risk(st: &State, row: &Value) -> Option<f64> {
    let f = |k: &str| row.get(k).and_then(Value::as_f64);
    let r = edet_kernel::risk::member_risk(
        f("backing")?,
        f("debt")?,
        f("d_in").unwrap_or(0.0),
        f("d_out").unwrap_or(0.0),
        st.params.get(ParamKey::RiskK),
        st.params.v_base,
    );
    Some((r * 100.0).round() / 100.0)
}

/// **A member's risk figure as `viewer`'s wallet reads it** on the members
/// list (`Day::with_risk`), for a line that shows it without a lookup.
pub fn risk_seen(world: &World, viewer: Option<MemberId>, member: MemberId) -> Option<f64> {
    let st = world.st();
    let m = st.members.get(&member)?;
    let (row, _) = edet_view::disclose::member_row(st, m, viewer, &|id| Some(st.capacity_of(id)));
    row_risk(st, &row)
}
