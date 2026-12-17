//! What a person is told of their dealings with others: the terms of a trade, who they trust, the ledger's
//! record, and a line for each party they deal with.

use crate::fmt_minor;
use crate::world::World;

/// What a trade the note carries comes to if it stays off the ledger, where
/// the town settles it (`EconomyConfig::settle_unrecorded`): in cash, a
/// person's sales before its purchases. What a decline of every offer of it
/// comes to follows (`DECLINED_PAID`, `DECLINED_UNBOUGHT_BUY`).
pub const UNRECORDED_BUY: &str = " What of it is not recorded on edet today is paid in cash when your day ends, \
     after what your sales today are paid: you pay them, if you have the cash.";

/// **A trade whose every offer on edet is declined before the day is over
/// is paid in cash then** (`World::settle_declined`).
pub const DECLINED_PAID: &str =
    " If every offer of it on edet is declined today, it is paid in cash the same way when the day is over.";

/// **A purchase the anchor records is not bought once declined**
/// (`World::anchor_records`, `World::settle_declined`): said to the anchor,
/// and to its seller.
pub const DECLINED_UNBOUGHT_BUY: &str =
    " If every offer of it on edet is declined today, you do not buy it, and no cash moves.";

pub const DECLINED_UNBOUGHT_SELL: &str =
    " If every offer of it on edet is declined today, they do not buy it, and no cash moves.";

/// **What a home is told of a service it needs** (`SocialConfig::services_ppm`),
/// after who supplies it for cash and who on edet: which of the two it is
/// bought from is the home's choice, made by recording it or not
/// (`World::settle_unrecorded`).
pub const SERVICE_EITHER: &str = " Recorded on edet today as a purchase from the second, it is theirs and paid as any \
     purchase on edet is, and what of it your offers leave off edet you pay them in cash when your day ends. Otherwise you buy it from the first in cash when your day ends, after what your sales today \
     are paid, if you have the cash; and if every offer of it on edet is declined today, from the first in cash the \
     same way when the day is over.";

/// **What a seller is told of its sale left off edet**: paid in cash as far
/// as the buyer's cash goes, and a buyer with less does not buy it
/// (`World::settle_in_cash`, `Economy::pay` takes the whole amount or
/// nothing). Told only "if they have the cash", probe 26's sellers learned
/// that a sale had not gone through from the next day's news.
pub const UNRECORDED_SELL: &str = " What of it is not recorded on edet today is paid in cash when your day ends: \
     they pay you, if they have the cash, and if they have less your sale to them does not go through.";

/// **What a home is told of its bill from the town's administration**
/// (`EconomyConfig::bills_to_anchor_ppm`): what it pays for, and that a
/// purchase of exactly it from the administration records it on edet.
pub const TOWN_BILL: &str = "for this month's light and water, rubbish collection, \
     street cleaning, parks, buses, schools, fire brigade and public works. Recorded on edet as a purchase of exactly \
     this amount from them, it is paid as any purchase on edet is.";

/// What becomes of the bill if it stays off the ledger: paid in cash as far
/// as the home's cash goes, between its sales and its purchases, and the rest
/// owed to the administration (`World::settle_bill`); recorded but its every
/// offer declined, the same when the day is over (`World::settle_declined`).
pub const UNRECORDED_BILL: &str = " Unless it is recorded on edet today, it is paid in cash when your day ends, \
     after what your sales today are paid and before what you buy: you pay them as much of it as your cash holds, \
     and the rest you owe them as an unpaid bill, paid out of your income after what you owe outside the town. If \
     every offer of it on edet is declined today, it is paid in cash the same way when the day is over.";

/// What a person with no account is told of a sale of theirs that its buyer,
/// a member, carries (`EconomyConfig::show_town_sales`); what a decline comes
/// to follows.
pub const CARRIED_SELL: &str = " They have an account on edet and you do not, so recording it there is theirs: their \
     purchase from you opens your account, and you are paid at once as far as their balance and the community's cover \
     reach, the rest an IOU they owe you.";

/// What becomes of a carried sale its buyer leaves off edet, a buyer other
/// than the anchor that records its purchases (`LEFT_OFF_UNBOUGHT_SELL`), as
/// any sale left off edet is (`UNRECORDED_SELL`).
pub const CARRIED_PAID: &str = " Unless they record it, they pay you in cash when their day ends, if they have the \
     cash, and if they have less your sale to them does not go through.";

/// What a member is told of its sale to the anchor that the anchor's note
/// carries (`SocialConfig::anchor_records_purchases`); what a decline comes
/// to follows.
pub const CARRIED_TO_ANCHOR: &str = " It is on their note as their purchase from you, and recording it on edet is \
     theirs: you are paid at once as far as their balance and the community's cover reach, the rest an IOU they owe \
     you.";

/// **What cash cannot pay of a trade every offer of which is declined is
/// owed** (`EconomyConfig::owe_unpaid_trades`): said after what the trade
/// comes to off the ledger, to the buyer and to the seller.
pub const DECLINED_OWES_BUY: &str =
    " What your cash cannot pay of it then you owe them, paid out of your income after your bills.";

/// **What the anchor leaves off edet of a purchase it records is not
/// bought** (`World::anchor_records`, `World::settle_unrecorded`): said to
/// the anchor, in place of what a purchase left off edet costs in cash, and
/// to its seller.
pub const LEFT_OFF_UNBOUGHT_BUY: &str =
    " What of it you do not record on edet today you do not buy, and no cash moves.";

pub const LEFT_OFF_UNBOUGHT_SELL: &str =
    " What of it they do not record on edet today they do not buy, and no cash moves.";

pub const DECLINED_OWES_SELL: &str = " What their cash cannot pay of it then they owe you.";

/// What kind of trade a drawn one is, where the town draws one: the custom of
/// that trade, said as such, and never what the person must do with it.
pub(super) fn terms_of(terms: Option<crate::world::economy::Terms>) -> &'static str {
    use crate::world::economy::Terms;
    match terms {
        Some(Terms::Credit) => " Trade like this usually goes on credit.",
        Some(Terms::Cash) => " Trade like this is usually paid in cash on the day.",
        None => "",
    }
}

/// **The people of this day's note**: whoever its trades name, the
/// administration its bill is owed to, and whoever opened an offer still
/// waiting for this person's signature. Each once, in person order, never the
/// person themself.
pub fn counterparties(world: &World, person: usize) -> Vec<usize> {
    let st = world.st();
    let p = &world.persons[person];
    let mut out = std::collections::BTreeSet::new();
    out.extend(p.money.buy_from.map(|(j, _)| j));
    out.extend(p.money.buy_or);
    out.extend(p.money.sell_to.map(|(j, _)| j));
    out.extend(p.money.town_sales.iter().map(|(j, _, _)| *j));
    out.extend(p.money.town_bill_due.map(|(a, _)| a));
    let (awaiting, _) = world.pool.for_party(st, p.party());
    for (_, e) in awaiting.iter().filter(|(_, e)| e.not_after_epoch >= st.epoch) {
        out.extend(world.person_of_party(&e.opener));
    }
    out.remove(&person);
    out.into_iter().collect()
}

/// **Who among the day's people this person knows and trusts, in one line**,
/// and nobody else. The person's own memory — a long acquaintance, or
/// somebody they have dealt with often — and not the ledger's: what the
/// wallet shows of each of them is still the dealings line beside the trade.
/// Empty where nobody in the day is trusted, or where trust is no relation of
/// the town.
pub fn trusted_line(world: &World, person: usize) -> String {
    if !world.social.trust_on() {
        return String::new();
    }
    let names: Vec<String> = counterparties(world, person)
        .into_iter()
        .filter(|o| world.social.trusts(person, *o))
        .map(|o| world.name_of(o))
        .collect();
    if names.is_empty() {
        return String::new();
    }
    format!("{TRUSTED_LINE}{}.\n", names.join(", "))
}

/// How the line naming the day's trusted people opens.
pub const TRUSTED_LINE: &str = "Among the people in your day, you know and trust: ";

/// **What the ledger has done so far, as one sentence of fact.** The town's
/// evidence for trusting it or not, in the figures and the words of the
/// wallet's own record line (`/network`, `community.record`, `recordOne`):
/// accounts, the members of them in default, the contracts paid through edet
/// and how many of them late, and the open ones. Where the wallet shows no
/// record (`recordNone`: nothing paid, open or in default) it says the honest
/// thing in its own words — nothing has been settled through it yet — and
/// what dissolves that is what people actually do.
///
/// **Accounts, never a share of the town.** A count of the households holding
/// an account would set the ledger's figure against the harness's own census
/// of the town, which no wallet can show — and the ledger's count is not of
/// households: a stranger seated from outside the town is an account too.
///
/// **A default is said beside what it is out of, and beside the cures**, as
/// the wallet's line says it: pilot-8's town read "14 stand in default" with
/// no total and no word of the 22 that came good after falling due, and kept
/// its trade in cash. Counted as `/network` counts them: a purchase paid in
/// full from negative debt left a record, not a debt that came good.
///
/// **Defaults are counted by member, as the node counts them**
/// (`NetworkAggregates::compute`): the members whose open default
/// (`Member.rep.open_default`, their expired rows) is above dust. One
/// purchase that defaults is several rows — the seller's remnant, a piece per
/// seed member, and their legs — so a count of rows counted one default many
/// times over. A seed member whose own leg is past its date is in default and
/// counted; **a leg is in none of the contract figures** (a row naming its
/// own debtor as its creditor, `own_leg_owed`): it is a member's share of
/// somebody else's default, no contract between two members.
///
/// **An account is a member that has not left**, active or suspended, as the
/// wallet's line counts them: a row that exited stays on the ledger and is
/// nobody's account.
pub fn ledger_record(world: &World) -> String {
    use edet_state::types::{ContractStatus, MemberStatus, Owed};
    let st = world.st();
    let rows = || st.contracts.values().filter(|c| c.debtor != c.creditor);
    let count = |f: &dyn Fn(&edet_state::types::Contract) -> bool| rows().filter(|c| f(c)).count();
    let paid = count(&|c| matches!(c.status, ContractStatus::Settled | ContractStatus::Cured) && c.owed != Owed::Paid);
    let cured = count(&|c| c.status == ContractStatus::Cured && c.owed != Owed::Paid);
    let open = count(&|c| c.status == ContractStatus::Active);
    let dust = st.params.dust_minor();
    let in_default = st.members.values().filter(|m| m.rep.open_default > dust).count();
    let accounts = st.members.values().filter(|m| m.status != MemberStatus::Exited).count();
    if paid + open + in_default == 0 {
        return format!(
            "Edet so far: {accounts} account(s) on it; no debt recorded on it has yet fallen due, so nobody here has \
             seen it paid or unpaid ({open} open).\n"
        );
    }
    let paid_line = match paid {
        1 => format!("1 contract paid through edet, {cured} late"),
        n => format!("{n} contracts paid through edet, {cured} of them late"),
    };
    format!("Edet so far: {accounts} accounts, {in_default} of them in default · {paid_line} · {open} open.\n")
}

/// **What this person's wallet knows of another member's default**
/// (`ui/wallet/src/lib/inDefault.ts`), off the disclosure the node applies to
/// this viewer: its open default (`Member.rep`, its rows past due and unpaid)
/// as served on its row, exact to the member itself and a validator and,
/// while amounts are sealed, rounded up to a power of two for anybody else;
/// and, where that figure is exact, the day the earliest of its rows in
/// default fell due — known only where the rows naming that debtor the viewer
/// is served (`disclose::contract_view`: its parties and a validator) add up,
/// to the minor unit, to the open default. `None` where the row serves no
/// open default above dust, and to a viewer with no account, whom no wallet
/// serves one.
pub struct InDefault {
    pub minor: u64,
    pub rounded: bool,
    pub since: Option<u64>,
}

pub fn default_seen(world: &World, viewer: Option<edet_state::types::MemberId>, id: u64) -> Option<InDefault> {
    use edet_state::state::State;
    use edet_state::types::ContractStatus;
    use serde_json::Value;
    let st = world.st();
    let viewer = viewer?;
    let m = st.members.get(&id)?;
    let minor = edet_view::disclose::member(st, id, Some(viewer))
        .get("open_default")
        .and_then(Value::as_f64)
        .map(State::to_minor)?;
    if minor <= st.params.dust_minor() {
        return None;
    }
    let rounded = st.params.seal_amounts >= 0.5 && !edet_view::disclose::full_access(st, m, Some(viewer));
    let mut since: Option<u64> = None;
    let mut total = 0u64;
    if !rounded {
        // Only rows of that debtor's default can be served as one, so only
        // they are asked how they are served.
        let defaulted = st
            .contracts
            .values()
            .filter(|c| c.debtor == id && c.status == ContractStatus::Expired);
        for c in defaulted {
            let v = edet_view::disclose::contract_view(c, st, Some(viewer));
            let outstanding = v.get("outstanding").and_then(Value::as_f64).map_or(0, State::to_minor);
            if v.get("debtor").and_then(Value::as_u64) != Some(id) || v["status"] != "expired" || outstanding == 0 {
                continue;
            }
            total += outstanding;
            since = Some(since.map_or(c.maturity_epoch, |s: u64| s.min(c.maturity_epoch)));
        }
    }
    Some(InDefault { minor, rounded, since: since.filter(|_| total == minor) })
}

/// The label the wallet shows in place of a member's risk figure while it is
/// in default (`risk.inDefault`, `lib/riskLabel.ts`).
pub const IN_DEFAULT: &str = "in default";

/// **Whether a buyer a note names is in default, said as the wallet says
/// it** (`requests.inDefault`, `requests.inDefaultUndated`): "{name} is in
/// default: {amount} unpaid since day {day}." where the wallet knows the day,
/// "{name} is in default: {amount} unpaid." where it does not, the amount
/// marked "≈" where it is rounded for this viewer, as every figure about
/// another member is (`default_seen`). Empty for a party in no default and
/// for a person with no account. What to do with it is the person's own:
/// nothing here says.
///
/// **Said only of the party that would owe**, to its seller: the buyer on
/// the day's sale and on an offer the seller is asked to sign, as the wallet
/// names only the debtor it scores (`Requests.svelte::defaultOf`). Nothing is
/// said of a seller to its buyer, nor of the administration or a supplier to
/// a home paying them: a payment takes nothing of its receiver's default on,
/// and pays what the receiver owes first.
pub fn in_default(world: &World, person: usize, other: usize) -> String {
    let Some(id) = world.persons.get(other).and_then(|p| p.member) else { return String::new() };
    let Some(d) = default_seen(world, world.persons[person].member, id) else { return String::new() };
    let amount = match d.rounded {
        true => format!("≈ {}", fmt_minor(d.minor)),
        false => fmt_minor(d.minor),
    };
    match d.since {
        Some(day) => format!(" {} is in default: {amount} unpaid since day {day}.", world.name_of(other)),
        None => format!(" {} is in default: {amount} unpaid.", world.name_of(other)),
    }
}

/// **What a member is told of buying from somebody with no account**: it
/// pays them as any seller, opens their account on one of its newcomers, and
/// stands behind their first purchase, from anybody, for one term and up to
/// what it pays them (`Seat.stood`), as the wallet says before the member
/// signs (`transactions.standsBehindSeller`).
pub const BUYING_FROM_A_NEWCOMER: &str = "They have no account on edet; a trade you record with them would open one. \
     If you buy from them, you pay them as you pay any seller, from your balance and then as far as the community \
     covers you, and they hold an IOU only for the rest; their account takes one of the newcomers you can bring in, \
     and you stand behind their first purchase, from anybody, for one term and up to what you pay them: if they do \
     not pay it, you owe the community the part it covered, and they then owe it to you.";

/// How `other` has dealt with `person` on the ledger, for the trade line:
/// what they paid this person, what they defaulted on, or nothing at all,
/// each by count and by amount. The one fact a wary person can act on about
/// a counterparty, and the one that says when caution has done its job. By
/// count alone a card that lets somebody owe more as they pay back had
/// nothing to size it by: probe 9's cooperative let a home with no record
/// owe 1,311 and then 1,463, and of its IOUs that followed a repaid one only
/// a third were larger.
pub fn dealings_with(world: &World, person: usize, other: usize, buying: bool) -> String {
    use edet_state::types::ContractStatus;
    let st = world.st();
    let Some(them) = world.persons.get(other).and_then(|p| p.member) else {
        // Buying from a newcomer pays them as any seller is paid, takes one
        // of the member's newcomers and stands behind the newcomer's first
        // purchase (`Seat.stood`); a newcomer's first purchase from a member
        // who brings them in is covered by that member's standing as far as
        // it reaches. Either way, unpaid, the member owes that part and the
        // newcomer owes the member.
        return match (world.persons[person].member, buying) {
            (Some(_), true) => format!(" {BUYING_FROM_A_NEWCOMER}"),
            (Some(_), false) => " They have no account on edet; a trade you record with them would open one. If you \
                                 sell to them, their first purchase is covered by your standing as far as it reaches: \
                                 if they do not pay, you owe that part and they owe you."
                .to_string(),
            (None, _) => " Neither of you has an account on edet.".to_string(),
        };
    };
    let Some(me) = world.persons[person].member else {
        return " You have no account on edet yet; a trade with them recorded on it would open yours.".to_string();
    };
    let between = |debtor, creditor| {
        st.contracts
            .values()
            .filter(move |c| c.debtor == debtor && c.creditor == creditor)
    };
    let tally = |amounts: Vec<u64>| (amounts.len(), amounts.iter().sum::<u64>());
    let (paid_me, paid_me_minor) = tally(
        between(them, me)
            .filter(|c| matches!(c.status, ContractStatus::Settled | ContractStatus::Cured))
            .map(|c| c.original)
            .collect(),
    );
    // What they owe this person is the IOU part alone: the part the community
    // covered paid this person at the sale and is owed to the community.
    let (owes_me_late, owes_me_late_minor) = tally(
        between(them, me)
            .filter(|c| c.status == ContractStatus::Expired && c.creditor_part() > 0)
            .map(|c| c.creditor_part())
            .collect(),
    );
    let (owes_me, owes_me_minor) = tally(
        between(them, me)
            .filter(|c| c.status == ContractStatus::Active && c.creditor_part() > 0 && !c.carried())
            .map(|c| c.creditor_part())
            .collect(),
    );
    // A carried row is owed to this person because its negative debt paid
    // the community for it (`Contract::carried`), not because it lent: said
    // as what it is, never as one more open contract.
    let carried_for_me = between(them, me).filter(|c| c.carried() && c.outstanding > 0).count();
    let (i_paid, i_paid_minor) = tally(
        between(me, them)
            .filter(|c| matches!(c.status, ContractStatus::Settled | ContractStatus::Cured))
            .map(|c| c.original)
            .collect(),
    );
    let (i_owe, i_owe_minor) = tally(
        between(me, them)
            .filter(|c| matches!(c.status, ContractStatus::Active | ContractStatus::Expired) && c.creditor_part() > 0)
            .map(|c| c.creditor_part())
            .collect(),
    );
    if paid_me + owes_me_late + owes_me + carried_for_me + i_paid + i_owe == 0 {
        return " You have never traded with them on edet.".to_string();
    }
    let mut parts = Vec::new();
    if paid_me > 0 {
        parts.push(format!("they have paid you {paid_me} time(s) on edet, {} in all", fmt_minor(paid_me_minor)));
    }
    if owes_me_late > 0 {
        parts.push(format!("they are past due on {owes_me_late} debt(s) to you, {}", fmt_minor(owes_me_late_minor)));
    }
    if owes_me > 0 {
        parts.push(format!("they owe you {owes_me} open contract(s), {} in all", fmt_minor(owes_me_minor)));
    }
    if carried_for_me > 0 {
        parts.push(format!(
            "part of your negative debt paid the community for {carried_for_me} of their debt(s) that fell due unpaid, \
             and they owe it back to you for one more term"
        ));
    }
    if i_paid > 0 {
        parts.push(format!("you have paid them {i_paid} time(s), {} in all", fmt_minor(i_paid_minor)));
    }
    if i_owe > 0 {
        parts.push(format!("you owe them {i_owe}, {} in all", fmt_minor(i_owe_minor)));
    }
    let mut s = parts.join("; ");
    if let Some(first) = s.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    format!(" {s}.")
}

/// **A seed member's own leg, in the wallet's words** (`lib/due.ts::owedToWhom`,
/// `ContractCard`): the levy lends it a slice each day over the term after
/// its date, so partly lent it is what is owed back to members beside what is
/// still owed to the community, and lent whole it is owed back to members.
/// Read by its parts it would say the person owes itself. A leg nothing has
/// lent yet is named as the share of the default it answers (`Member.legs`):
/// by its parts it read "X to the community", and pilot-10's seed members,
/// owing seventy-one of them, never spoke of one. `None` for every other row.
pub(super) fn own_leg_owed(
    c: &edet_state::types::Contract,
    piece: Option<edet_state::types::ContractId>,
) -> Option<String> {
    use edet_state::types::Owed;
    if c.debtor != c.creditor {
        return None;
    }
    let share = match piece {
        Some(p) => format!("your share of contract {p}'s default, which you stood behind"),
        None => "your share of a default you stood behind".to_string(),
    };
    let how = format!(
        "{share}, lent a slice each day over the term after its date by the community's reserve and its members' \
         negative debt"
    );
    match c.owed {
        Owed::Levy => Some(format!(
            "{} owed back to members — {how}; your sales pay it first, and it goes back to them",
            fmt_minor(c.outstanding)
        )),
        Owed::Community if c.lent > 0 => Some(format!(
            "{} owed back to members, {} still owed to the community — {how}; your sales pay it, what is owed back \
             first",
            fmt_minor(c.lent),
            fmt_minor(c.community_part())
        )),
        Owed::Community if piece.is_some() => Some(format!(
            "{} to the community — {share}; your sales pay it, and left unpaid past its date it is lent to you a \
             slice each day over the term after by the community's reserve and its members' negative debt, which \
             you then owe back to them",
            fmt_minor(c.community_part())
        )),
        _ => None,
    }
}
