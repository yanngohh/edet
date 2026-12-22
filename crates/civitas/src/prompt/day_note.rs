//! The note each day opens with: what is owed and falls due, what waits to be signed, who is notified, the
//! square, and the published figures.

use crate::fmt_minor;
use crate::world::World;

use super::dealings::{
    dealings_with, default_seen, in_default, ledger_record, own_leg_owed, terms_of, trusted_line, CARRIED_PAID,
    CARRIED_SELL, CARRIED_TO_ANCHOR, DECLINED_OWES_BUY, DECLINED_OWES_SELL, DECLINED_PAID, DECLINED_UNBOUGHT_BUY,
    DECLINED_UNBOUGHT_SELL, IN_DEFAULT, LEFT_OFF_UNBOUGHT_BUY, LEFT_OFF_UNBOUGHT_SELL, SERVICE_EITHER, TOWN_BILL,
    UNRECORDED_BILL, UNRECORDED_BUY, UNRECORDED_SELL,
};
use super::{cut, leg_days};

/// How many of the square's posts a note carries, and how much of each.
pub const SQUARE_IN_NOTE: usize = 8;

pub const POST_IN_NOTE: usize = 280;

/// How far ahead a note names a debt as falling due: a week, inside the
/// minimum term, so a sale a person makes after reading it is still in time.
pub const DUE_SOON_DAYS: u64 = 7;

const _: () = assert!(DUE_SOON_DAYS < edet_kernel::constants::MIN_TERM_EPOCHS);

/// How many contracts a note lists under one heading before it counts the rest.
const DEBTS_LISTED: usize = 6;

/// Waiting offers a note lists with how each would be paid; the rest are
/// counted, and the `offers` tool shows them all.
const OFFERS_LISTED: usize = 8;

/// **What this person owes on the ledger and when**, which nothing else in a
/// note said. Pilot-3's 181 defaults were every one a debtor who held the
/// means to pay on the day it expired, because a day opened on bills, trades,
/// offers and the square, and a contract fell due in silence. The wallet's
/// `my_account` always had the list; a person who was not told to look did not
/// look.
///
/// Past due first, then what is carried over, then what falls due within the
/// week, then one line for the rest. Each line names whom the debt is owed to
/// — the community for what it covered, the seller for an IOU — and then,
/// once, what pays them: what the person is paid ON EDET, which pays their
/// debts due soonest first, and for a debt to a person also a repayment that
/// person signs. **A sale paid in cash pays nothing here**: pilot-9's note
/// said "what you receive from any sale pays it" in a town that settled most
/// sales in cash, and 170 of its 174 debts that fell due unpaid were owed by
/// somebody holding the cash on the day, with 15 repayments offered.
///
/// **A carried row is said as the carry it is** (`sale::carry`,
/// `Contract::carried`), in the wallet's words (`contracts.carriedTitle`):
/// the covered part of a purchase that fell due unpaid, paid to the
/// community by a member's negative debt past its date and owed to that
/// member for one more term, then handed back and a default. By its parts it
/// read "X to <holder>", an IOU like any other, and the debtor was never told
/// that another member's negative debt had paid the community for it.
///
/// Then the balance, and what the wallet says beside it (`lib/lapse.ts`,
/// `myWallet.parkedNote`): that it keeps its value, lends to the share of a
/// default left unpaid by the member that stood behind it, in the levy's
/// order, and, held past its date, may carry a covered debt that falls due
/// unpaid; or, while the person lists
/// beneficiaries, the day its oldest part runs down into them by. Before it,
/// the first purchases the person stands behind that fall due within the week
/// (`stood_behind_due`): what lands on it if they are not paid. A seed
/// member's own leg past its date is named as the wallet names it
/// (`own_leg_owed`). What the person's negative debt carries for others is
/// said beside what the levy owes back (`receivables.intro`).
pub fn debts_due(world: &World, person: usize) -> String {
    use edet_state::types::ContractStatus;
    let st = world.st();
    let Some(me) = world.persons[person].member else { return String::new() };
    let today = st.epoch;
    let mut owed: Vec<&edet_state::types::Contract> = st
        .contracts
        .values()
        .map(|c| &**c)
        .filter(|c| c.debtor == me && c.outstanding > 0)
        .filter(|c| matches!(c.status, ContractStatus::Active | ContractStatus::Expired))
        .collect();
    owed.sort_by_key(|c| (c.maturity_epoch, c.id));
    let to = |id: u64| {
        world
            .person_of_member(id)
            .map(|p| world.name_of(p))
            .unwrap_or_else(|| format!("member {id}"))
    };
    // Whom a row is owed to, in the parts a payment reaches it in: the covered
    // part to the community, the rest to its creditor — or, for a seed
    // member's own leg past its date, what the levy has lent of it back to
    // the members who lent it and the rest still to the community.
    let whom = |c: &edet_state::types::Contract| {
        let piece = st
            .members
            .get(&me)
            .and_then(|m| m.legs.iter().find(|&&(leg, _)| leg == c.id))
            .map(|&(_, p)| p);
        if let Some(leg) = own_leg_owed(c, piece) {
            return leg;
        }
        let (community, creditor) = (c.community_part(), c.creditor_part());
        match (community > 0, creditor > 0) {
            (true, true) => {
                format!("{} to the community and {} to {}", fmt_minor(community), fmt_minor(creditor), to(c.creditor))
            }
            (true, false) => format!("{} to the community", fmt_minor(community)),
            _ => format!("{} to {}", fmt_minor(creditor), to(c.creditor)),
        }
    };
    // A piece of a default its holder still owes its share of
    // (`edet_state::in_kind_part`): no repayment in kind reaches what the share
    // stands on, and a receipt pays it whole.
    let reach = |c: &edet_state::types::Contract| {
        let r = edet_state::in_kind_part(st, c);
        match (c.debtor != c.creditor && c.creditor_part() > r, r) {
            (true, 0) => format!(
                "; {} still owes the community its share of this default, and until that is paid no repayment in \
                 kind reaches it: negative debt you are paid does",
                to(c.creditor)
            ),
            (true, r) => format!(
                "; {} still owes the community its share of this default, and until that is paid a repayment in kind \
                 reaches only {} of it: negative debt you are paid reaches all of it",
                to(c.creditor),
                fmt_minor(r)
            ),
            (false, _) => String::new(),
        }
    };
    let mut out = String::new();
    let when = |due: u64| match due.saturating_sub(today) {
        0 => "today".to_string(),
        1 => "tomorrow".to_string(),
        n => format!("in {n} days"),
    };
    let past: Vec<_> = owed
        .iter()
        .filter(|c| c.status == ContractStatus::Expired || c.maturity_epoch < today)
        .collect();
    // Carried rows are never past due: the boundary hands one back before
    // the sweep reaches its date.
    let carried: Vec<_> = owed.iter().filter(|c| c.carried() && c.maturity_epoch >= today).collect();
    let soon: Vec<_> = owed
        .iter()
        .filter(|c| c.status == ContractStatus::Active && c.maturity_epoch >= today && !c.carried())
        .filter(|c| c.maturity_epoch <= today + DUE_SOON_DAYS)
        .collect();
    if !past.is_empty() {
        out.push_str("Past due and unpaid on the ledger, counting against you every day:\n");
        for c in past.iter().take(DEBTS_LISTED) {
            out.push_str(&format!(
                "- contract {}: {}, was due on day {}{}.\n",
                c.id,
                whom(c),
                c.maturity_epoch,
                reach(c)
            ));
        }
        if past.len() > DEBTS_LISTED {
            out.push_str(&format!("- and {} more past due.\n", past.len() - DEBTS_LISTED));
        }
    }
    if !carried.is_empty() {
        out.push_str(CARRIED_OVER);
        for c in carried.iter().take(DEBTS_LISTED) {
            out.push_str(&format!(
                "- contract {}: {} to {}, due on day {} ({}).\n",
                c.id,
                fmt_minor(c.outstanding),
                to(c.creditor),
                c.maturity_epoch,
                when(c.maturity_epoch)
            ));
        }
        if carried.len() > DEBTS_LISTED {
            out.push_str(&format!("- and {} more carried over.\n", carried.len() - DEBTS_LISTED));
        }
    }
    if !soon.is_empty() {
        out.push_str("Falling due on the ledger:\n");
        for c in soon.iter().take(DEBTS_LISTED) {
            out.push_str(&format!(
                "- contract {}: {}, due on day {} ({}){}.\n",
                c.id,
                whom(c),
                c.maturity_epoch,
                when(c.maturity_epoch),
                reach(c)
            ));
        }
        if soon.len() > DEBTS_LISTED {
            out.push_str(&format!("- and {} more within the week.\n", soon.len() - DEBTS_LISTED));
        }
    }
    if !past.is_empty() || !soon.is_empty() {
        out.push_str(DEBTS_PAID_BY);
    }
    // What a repayment in kind reaches: an IOU or a carried piece, owed
    // whole to its holder, and never a debt to the community, a member's own
    // leg, or the part of a piece its holder still owes a share for.
    let in_kind = |c: &&&edet_state::types::Contract| c.debtor != c.creditor && edet_state::in_kind_part(st, c) > 0;
    if past.iter().chain(&carried).chain(&soon).any(in_kind) {
        out.push_str(match world.cfg.economy.settle_unrecorded {
            true => REPAY_BY_TODAYS_SALE,
            false => REPAY_A_PERSON,
        });
    }
    let later = owed.len() - past.len() - carried.len() - soon.len();
    if later > 0 {
        let after_the_week = |c: &&&edet_state::types::Contract| {
            c.status == ContractStatus::Active && !c.carried() && c.maturity_epoch > today + DUE_SOON_DAYS
        };
        let next = owed
            .iter()
            .filter(after_the_week)
            .map(|c| c.maturity_epoch)
            .min()
            .unwrap_or(today);
        let total: u64 = owed.iter().filter(after_the_week).map(|c| c.outstanding).sum();
        out.push_str(&format!(
            "You owe {} on {later} other contract(s) on the ledger; the next falls due on day {next}.\n",
            fmt_minor(total)
        ));
    }
    out.push_str(&stood_behind_due(world, me, today, DUE_SOON_DAYS));
    if let Some(m) = st.members.get(&me).filter(|m| m.pos > 0) {
        let oldest = m.pos_parts.first().copied();
        // As the wallet shows it: one figure under "Debt", below zero when the
        // community owes the member — a negative debt, spendable with anybody.
        out.push_str(&format!(
            "Your debt on the ledger is -{}: a negative debt, which the community owes you and you spend with any member",
            fmt_minor(m.pos)
        ));
        match oldest {
            // A part past its stamp is offered whole at the next boundary.
            Some((stamp, part)) if !m.beneficiaries.is_empty() => out.push_str(&format!(
                "; while you list beneficiaries it runs down into their debts to the community: your oldest \
                 part, {} now, by day {}",
                fmt_minor(part),
                stamp.max(today + 1)
            )),
            // The levy's order, as the wallet says it (`myWallet.debtHelpKeeps`,
            // `sale::levy_order`): a holder that is no seed member lends only
            // after the reserve and the seed members' negative debt, and first
            // by its parts past their date.
            _ => out.push_str(
                "; it keeps its value, and when the member that stood behind a covered default leaves its share \
                 unpaid past its date, the share is lent a slice each day by the community's reserve, then seed \
                 members' negative debt, then the parts of anyone's negative debt past their date, then everyone's \
                 in proportion to what each holds, and that member owes back what yours lent",
            ),
        }
        out.push_str(PARKED_CARRIES);
        out.push_str(".\n");
    }
    if let Some(m) = st.members.get(&me).filter(|m| m.levied > 0) {
        // As the wallet shows it beside the balance (`myWallet.leviedBody`).
        out.push_str(&format!(
            "Owed back to you: {} — what your negative debt lent to cover a share of a default left unpaid by the \
             member that stood behind it; it comes back as that member pays, by selling, and as the defaulter pays \
             through it.\n",
            fmt_minor(m.levied)
        ));
    }
    let carried_for_me: Vec<_> = st
        .contracts
        .values()
        .filter(|c| c.creditor == me && c.carried() && c.outstanding > 0)
        .collect();
    if !carried_for_me.is_empty() {
        let total: u64 = carried_for_me.iter().map(|c| c.outstanding).sum();
        let next = carried_for_me.iter().map(|c| c.maturity_epoch).min().unwrap_or(today);
        out.push_str(&format!(
            "Owed to you, carried over: {} contract(s), {} in all, the next due on day {next}. {CARRIED_FOR_YOU}\n",
            carried_for_me.len(),
            fmt_minor(total)
        ));
    }
    let owed_to_me: Vec<_> = st
        .contracts
        .values()
        .filter(|c| c.creditor == me && c.debtor != me && c.creditor_part() > 0 && c.status == ContractStatus::Expired)
        .collect();
    if !owed_to_me.is_empty() {
        let total: u64 = owed_to_me.iter().map(|c| c.creditor_part()).sum();
        out.push_str(&format!(
            "Owed to you and past due: {} contract(s), {} in all. Your wallet lists them.\n",
            owed_to_me.len(),
            fmt_minor(total)
        ));
    }
    out
}

/// **The first purchases a member stands behind that fall due within
/// `window` days**, as the wallet announces them (`due.ts`,
/// `waiting.behindBodySoon`): an active row naming it as guarantor and
/// somebody else as debtor, with something covered left to land on it — the
/// covered part still owed to the community, or the whole of a piece carried
/// over (`loss::substitute_guarantor`). Up to its day and not past it: the
/// sweep lands what is left on the member as its own share, said among its
/// own debts from then.
///
/// Probe 29's inviter stood behind a newcomer's 395.80, read nothing of it
/// for the week before it fell due, and on the day before declined a
/// purchase from that newcomer that would have paid 236.64 of it; the next
/// day it lost its 95.73 balance and owed the community 300.07.
pub fn stood_behind_due(world: &World, me: u64, today: u64, window: u64) -> String {
    use edet_state::types::ContractStatus;
    let st = world.st();
    let mut rows: Vec<_> = st
        .contracts
        .values()
        .filter(|c| c.guarantor == Some(me) && c.debtor != me && c.status == ContractStatus::Active)
        .filter(|c| c.maturity_epoch >= today && c.maturity_epoch <= today + window)
        .map(|c| (c, if c.carried() { c.outstanding } else { c.community_part() }))
        .filter(|&(_, lands)| lands > 0)
        .collect();
    if rows.is_empty() {
        return String::new();
    }
    rows.sort_by_key(|(c, _)| (c.maturity_epoch, c.id));
    let name = |id: u64| {
        world
            .person_of_member(id)
            .map(|p| world.name_of(p))
            .unwrap_or_else(|| format!("member {id}"))
    };
    let when = |due: u64| match due.saturating_sub(today) {
        0 => "today".to_string(),
        1 => "tomorrow".to_string(),
        n => format!("in {n} days"),
    };
    let mut out = String::from("First purchases you stand behind, falling due on the ledger:\n");
    for (c, lands) in rows.iter().take(DEBTS_LISTED) {
        out.push_str(&format!(
            "- contract {}: the first purchase of {}, {} of it covered on your standing{}, due on day {} ({}).\n",
            c.id,
            name(c.debtor),
            fmt_minor(*lands),
            if c.carried() { " and carried over a term" } else { "" },
            c.maturity_epoch,
            when(c.maturity_epoch)
        ));
    }
    if rows.len() > DEBTS_LISTED {
        out.push_str(&format!("- and {} more within the week.\n", rows.len() - DEBTS_LISTED));
    }
    out.push_str(STOOD_BEHIND_PAID_BY);
    if rows.iter().any(|(c, _)| !c.carried()) {
        out.push_str(STOOD_BEHIND_UNPAID);
    }
    if rows.iter().any(|(c, _)| c.carried()) {
        out.push_str(STOOD_BEHIND_CARRIED_UNPAID);
    }
    out.push('\n');
    out
}

/// **What pays down a first purchase a member stands behind**: whatever its
/// debtor is paid on edet, the member's own purchase from them included
/// (`waiting.behindBodySoon`).
pub const STOOD_BEHIND_PAID_BY: &str = "What they are paid on edet pays it down, by you or any buyer.";

/// **What lands on the member if it is still unpaid** (`loss::substitute_guarantor`,
/// `sale::carry`): what the carry does not take, paid first from the member's
/// negative debt, the rest its own debt to the community, the debtor then
/// owing it to the member.
pub const STOOD_BEHIND_UNPAID: &str = " Still unpaid when its day closes, the part the community covered may be \
     carried over a term by members' negative debt, and what is not carried you owe the community, your negative debt \
     paying it first, and they then owe it to you.";

/// **The same for a piece already carried over**, which is not carried again
/// (`waiting.behindBodySoonCarried`).
pub const STOOD_BEHIND_CARRIED_UNPAID: &str = " A piece already carried over is not carried again: still unpaid when \
     its day closes, you owe the community what it covered, your negative debt paying it first, and they then owe it \
     to you.";

/// **How many newcomers this member can bring in now**, as the wallet's own
/// home screen puts it (`offers.seatsLeft`, `lib/seats.ts::seatsNow`):
/// `seat_reach` over the SEAT unit (`SeatFraction × v_base`) while its
/// headroom pays the bond a seating trade sets aside, plus the rows the
/// member's buyers' reach carries for it (`seats_drawable`), the ledger's
/// arithmetic and not a second rule: a defaulter's reach carries seats its
/// debt leaves no headroom to take. A wallet shows this line on opening; a
/// person in a run saw `capacity 0.00` and two raw numbers under
/// `operation_bond`, and every founder of pilot-4 read the zero as "I cannot
/// open anybody's account" for seventy-eight days.
pub fn seats_left(world: &World, person: usize) -> Option<u64> {
    let st = world.st();
    let id = world.persons[person].member?;
    let unit = st.params.seat_unit();
    let own = if st.bond_headroom_minor(id) >= st.params.bond_unit_minor() {
        (st.seat_reach(id) / unit).floor() as u64
    } else {
        0
    };
    (unit > 0.0).then(|| own + st.drawable_seats(id))
}

fn seats_line(world: &World, person: usize) -> String {
    match seats_left(world, person) {
        Some(n) => format!("Your wallet shows: newcomers you can bring in: {n}.\n"),
        None => String::new(),
    }
}

/// What a person holds in cash and owes in unpaid bills, as both notes say it.
/// **What stands behind what this person sells** (`EconomyConfig::stock`):
/// the goods it holds, what they cost it and what sales they cover at today's
/// prices; a full day of its work, and what is left of today's; an employed
/// home's day at work; and where its goods set its price, how far from the
/// town's. The cooperative's is what it holds (`cooperative_line`). Its own
/// facts and nobody else's, said as they are; empty where the town has no
/// goods and hours, and for the administration, which is supplied from
/// outside the town.
fn stock_line(world: &World, person: usize) -> String {
    let e = &world.economy;
    let Some(stock) = world.cfg.economy.stock else { return String::new() };
    if Some(person) == e.supplier {
        return String::new();
    }
    if Some(person) == e.anchor {
        return cooperative_line(world, person);
    }
    let p = &e.purses[person];
    let mut parts = Vec::new();
    if let Some(g) = p.goods {
        let covers = (g.held as u128 * crate::world::economy::PPM as u128 / stock.goods_ppm as u128) as u64;
        parts.push(format!(
            "Goods: you hold goods that cost you {}; at today's prices they cover sales of {}.",
            fmt_minor(g.cost),
            fmt_minor(e.worth(person, covers))
        ));
    }
    parts.push(match (e.own_hours(person), p.employed) {
        (false, _) => format!(
            "Hours: today you are at work for your employer. Your hours are your own two days in seven, next in {} \
             day(s).",
            e.days_to_own_hours(person)
        ),
        (true, employed) => {
            let (day, left) = (e.worth(person, e.full_day(person)), e.worth(person, e.day_left(person)));
            let own = if employed { "your hours are your own today, one of your two days in seven; " } else { "" };
            let rest = match left < day {
                true => format!(", and what is left of today's for {}", fmt_minor(left)),
                false => String::new(),
            };
            format!("Hours: {own}a full day of your work sells for {}{rest}.", fmt_minor(day))
        }
    });
    if let Some(pct) = price_pct(world, person) {
        parts.push(format!("With the goods you hold, what you sell is priced {pct} the town's today."));
    }
    format!("{}\n", parts.join(" "))
}

/// **How far a goods home's price is from the town's today**
/// (`Stock::priced`), as "17% above" or "8% below": none where the town
/// does not price goods, for anybody else, and where it rounds to the
/// town's.
pub fn price_pct(world: &World, seller: usize) -> Option<String> {
    let e = &world.economy;
    world.cfg.economy.stock.filter(|s| s.priced)?;
    if Some(seller) == e.anchor {
        return None;
    }
    let p = &e.purses[seller];
    p.goods?;
    let ppm = crate::world::economy::PPM as i64;
    let pct = (p.price_ppm as i64 - ppm) * 100;
    let pct = (pct + pct.signum() * ppm / 2) / ppm;
    match pct {
        0 => None,
        x if x > 0 => Some(format!("{x}% above")),
        x => Some(format!("{}% below", -x)),
    }
}

/// **What stands between the cooperative and an order it can act on today**,
/// said beside the order's request wherever the cooperative reads it
/// (`world::orders`): what kind of service it is and since when it waits;
/// then, once what it holds covers it, that it does, whether or not a member
/// was paired with it this morning; or else the member of a trade that
/// supplies it paired with it, whose purchase is on the cooperative's note to
/// record and whose signature makes the work or goods its to sell before the
/// day ends. Probe 35's cooperative read its requests with none of this the
/// evening they arrived, held nothing, and declined 128 of 129 orders as
/// sales it could not fulfil. Probe 40's, told at its closing session on days
/// 34 and 60 that the work would be its once the member signed, when the
/// member had signed in the round, left both orders unsold, and the work it
/// held for them was gone at night. None for an order it cannot act on
/// today, which its notes count and do not list (`orders_read`), for anybody
/// else, and for a request that is no order.
fn order_state(world: &World, person: usize, digest: &str) -> Option<String> {
    if world.economy.anchor != Some(person) || !world.economy.stocked() {
        return None;
    }
    let o = world.orders.get(digest)?;
    let (has, theirs, yours) = match o.of {
        crate::world::stock::Of::Goods => ("the goods", "goods", "the goods are"),
        crate::world::stock::Of::Work => ("the hours", "work", "the work is"),
    };
    let kind = kind_name(world, o.kind);
    let named = world.kind_of(o).is_some_and(|k| !k.trades.is_empty());
    let held = world.economy.supply_order(digest, o.amount).short.is_none();
    let today = o.day == world.tick;
    let then = match (o.member, held) {
        (_, true) => "what you hold covers it, and the request waits for your signature".to_string(),
        (Some(m), false) => {
            let trade = match named {
                true => format!(", {},", crate::with_article(&world.persons[m].card_name)),
                false => String::new(),
            };
            format!(
                "{}{trade} has {has} for it today: your purchase of {} of their {theirs} is on your note to record, \
                 and once they sign it {yours} yours to sell to {} before the day ends",
                world.name_of(m),
                fmt_minor(world.economy.anchor_cost(o.amount)),
                world.name_of(o.person)
            )
        }
        (None, false) => return None,
    };
    let since = match today {
        true => "asked today".to_string(),
        false => format!("since day {}", world.genesis_epoch + o.day),
    };
    Some(format!(" An order of {kind}, {since}: {then}."))
}

/// **The orders waiting on the cooperative, as its notes read them**
/// (`world::orders`): each it can act on today on its request's line, with
/// what stands between it and the sale (`offer_line`, `order_state`), oldest
/// first and every one of them, for an order is the cooperative's work and
/// the cap on offers listed is for everybody else's; and how many others
/// wait for a member who can supply them, by number alone. Probe 36's
/// cooperative, shown every order with a line saying the next morning's note
/// names a member, declined four of six as orders it could not serve that
/// day. Empty for anybody else.
fn orders_read(world: &World, person: usize) -> String {
    if world.economy.anchor != Some(person) || !world.economy.stocked() {
        return String::new();
    }
    let st = world.st();
    let (awaiting, _) = world.pool.for_party(st, world.persons[person].party());
    let mut orders: Vec<_> = awaiting
        .iter()
        .filter(|(_, e)| e.not_after_epoch >= st.epoch)
        .filter_map(|(d, e)| world.orders.get(&crate::hex(d)).map(|o| (o.day, crate::hex(d), *d, e)))
        .collect();
    orders.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let (mut lines, mut waiting) = (Vec::new(), 0);
    for (_, hex, d, e) in orders {
        let Some(line) = offer_line(world, person, &d, &e.tx) else { continue };
        match order_state(world, person, &hex) {
            Some(state) => lines.push(format!("- {line}{state}\n")),
            None => waiting += 1,
        }
    }
    let mut out = String::new();
    if !lines.is_empty() {
        out.push_str("Orders waiting for your signature:\n");
        out.push_str(&lines.concat());
    }
    if waiting > 0 {
        let more = if lines.is_empty() { "" } else { " more" };
        out.push_str(&format!(
            "{waiting}{more} order(s) wait for a member who can supply them: the morning one can, your note names \
             that member beside the order.\n"
        ));
    }
    out
}

/// What the town calls a kind of service (`SocialConfig::service_kinds`).
fn kind_name(world: &World, kind: Option<usize>) -> String {
    kind.and_then(|k| world.cfg.social.service_kinds.get(k))
        .map_or("a service".to_string(), |k| k.name.clone())
}

/// **What the cooperative holds**, which is all it sells
/// (`EconomyConfig::stock`): the goods on its shelves and what they cost it,
/// and the members' work it bought today, gone when the day ends; and where
/// it takes a margin (`Stock::anchor_margin_ppm`), that it sells above what
/// it pays and what the difference does: the ledger pays it into its IOUs,
/// the one due first first.
fn cooperative_line(world: &World, person: usize) -> String {
    let p = &world.economy.purses[person];
    let shelves = p.goods.unwrap_or_default();
    let mut out = format!(
        "You hold: goods that cost you {}; work bought today {}, gone when the day ends.\n",
        fmt_minor(shelves.cost),
        fmt_minor(p.work_cost)
    );
    let margin = world.economy.anchor_margin_ppm();
    if margin > 0 {
        let tenths = (margin + 500) / 1000;
        let pct = match tenths % 10 {
            0 => format!("{}%", tenths / 10),
            t => format!("{}.{t}%", tenths / 10),
        };
        out.push_str(&format!(
            "You sell at {pct} above what you pay your members: what your customers pay above it pays your own \
             IOUs to your members before their dates, and is your reserve against customers who do not pay.\n"
        ));
    }
    out
}

/// **Where this person cannot supply the whole of a sale today**
/// (`EconomyConfig::stock`): what it can, and what stops it.
fn can_supply(world: &World, person: usize, amount: u64) -> String {
    let s = world.economy.supply(person, amount, None);
    let Some(short) = s.short else { return String::new() };
    use crate::world::stock::Short;
    let why = match short {
        Short::Goods => "your goods cover no more",
        Short::Hours if !world.economy.own_hours(person) => "your hours today are your employer's",
        Short::Hours => "your day has no more work left in it",
        Short::Held => "that is all you hold",
    };
    match s.amount {
        0 => format!(" You can supply none of it: {why}."),
        a => format!(" You can supply {} of it: {why}.", fmt_minor(a)),
    }
}

/// **What a purchase is to this person's goods** (`EconomyConfig::stock`):
/// bought of a home whose trade works with goods by a home whose trade does,
/// it goes into its goods, where homes restock only a restock
/// (`Stock::restock_below_ppm`); and the seller's price, where its goods move
/// it off the town's (`Stock::priced`).
fn goods_bought(world: &World, person: usize, seller: usize, restock: bool) -> String {
    let e = &world.economy;
    let Some(stock) = world.cfg.economy.stock else { return String::new() };
    let home = |i: usize| e.purses[i].goods.is_some() && Some(i) != e.anchor && Some(i) != e.supplier;
    let into = match home(person) && home(seller) && (restock || stock.restock_below_ppm.is_none()) {
        true => " Bought, it goes into your goods.",
        false => "",
    };
    let price =
        price_pct(world, seller).map_or(String::new(), |pct| format!(" Their prices today are {pct} the town's."));
    format!("{price}{into}")
}

/// **A restock as its home's note says it** (`world::restock`): how low its
/// goods are against what it opened with, and what it needs of whom, of
/// which trade, to restock them.
fn restock_of(world: &World, person: usize, seller: usize, amount: u64) -> String {
    let (held, opening) = world.economy.purses[person].goods.map_or((0, 0), |g| (g.held, g.opening));
    let pct = (held as u128 * 100 / opening.max(1) as u128) as u64;
    format!(
        "Your restock: your goods are down to {pct}% of what you opened with, and you need {} of what {}{}, {}, \
         supplies today to restock them.",
        fmt_minor(amount),
        world.name_of(seller),
        who_to_you(world, person, seller),
        crate::with_article(&world.persons[seller].card_name)
    )
}

fn cash_held(purse: &crate::world::economy::Purse) -> String {
    let to_town = match purse.arrears_to_anchor {
        0 => String::new(),
        x => format!(", {} of it to the town administration", fmt_minor(x)),
    };
    let bills = match purse.unpaid_bills() {
        0 => String::new(),
        x => format!(" and owe {} in unpaid bills{to_town}", fmt_minor(x)),
    };
    // What it owes households for trades its cash could not pay
    // (`Purse::owed`).
    let trades = match purse.owed_for_trades() {
        0 => String::new(),
        x => format!(", and owe {} to people for trades your cash could not pay", fmt_minor(x)),
    };
    format!("{} in cash{bills}{trades}", fmt_minor(purse.cash))
}

/// **How a purchase of `amount` from `seller` would be paid as it stands**,
/// at the term a trade is offered at most often, in the words the buyer's
/// wallet uses (`tools::cover_line`): what its negative debt pays, what the
/// community covers, and what is left as an IOU the seller holds on it.
fn purchase_as_it_stands(world: &World, person: usize, seller: usize, amount: u64) -> String {
    const TERM_DAYS: u64 = 30;
    let tx = edet_state::tx::Tx::Sale {
        seller: world.persons[seller].party(),
        buyer: world.persons[person].party(),
        amount: edet_state::state::State::from_minor(amount),
        maturity_epochs: TERM_DAYS,
        arb: None,
        offline: None,
    };
    serde_json::to_value(&tx)
        .ok()
        .and_then(|v| crate::tools::cover_line(world, person, &v, None))
        .map(|c| format!(" As it stands, at {TERM_DAYS} days: {c}."))
        .unwrap_or_default()
}

/// **The note a notification opens on**: what arrived today and waits for
/// this person's signature, and what an own day's note shows of the signer's
/// own debts (`debts_due`): a signature is given knowing what the signer owes
/// and when, which a note of the requests alone never said; and the cash it
/// holds, since declining an offer of a day's trade can be a payment in cash
/// (`if_declined`): probe 9's cooperative, shown no cash in these sessions,
/// declined work it then paid in cash it did not have. Nothing else of the
/// day — its business was the day's, and a phone that buzzes says why.
///
/// **The cooperative's closing session** (`World::closing_due`) opens on what
/// it holds, and reads every order waiting on it that it can act on once, on
/// its request's line with what stands between it and the sale, whenever it
/// arrived, and the others as a count (`orders_read`); a request that arrived
/// today and is no order is read as anybody's.
pub fn notified_note(world: &World, person: usize) -> String {
    let st = world.st();
    let p = &world.persons[person];
    let now = edet_swarm::driver::epochs(st.epoch);
    let (awaiting, _) = world.pool.for_party(st, p.party());
    let closing = world.economy.stocked() && world.economy.anchor == Some(person);
    let today: Vec<_> = awaiting
        .iter()
        .filter(|(_, e)| e.created_secs == now)
        .filter(|(d, _)| !closing || !world.orders.contains_key(&crate::hex(d)))
        .collect();
    let mut out = match today.is_empty() && closing {
        true => format!("Day {}, later.\nYour wallet is open again before the day ends.\n", st.epoch),
        false => format!(
            "Day {}, later.\nYour wallet has notified you: {} request(s) that arrived today wait for your signature.\n",
            st.epoch,
            today.len()
        ),
    };
    for (digest, entry) in &today {
        if let Some(line) = offer_line(world, person, digest, &entry.tx) {
            out.push_str(&format!("- {line}\n"));
        }
    }
    out.push_str(&orders_read(world, person));
    if let Some(purse) = world.economy.purses.get(person) {
        out.push_str(&format!("Money: you hold {}.\n", cash_held(purse)));
    }
    out.push_str(&stock_line(world, person));
    out.push_str(&debts_due(world, person));
    out.push_str("Answer it or leave it, and call end_day when you are done.\n");
    out
}

/// **An offer as its signer reads it**: who sent it, what it is, and how it
/// would be paid as it stands, as the wallet shows it beside a request
/// (`tools::cover_line`). The split lived only in the `offers` tool, which
/// pilot-10's signers rarely called: they decided most sales on the
/// description alone, and the few who looked declined almost every offer
/// whose card read "not covered".
///
/// **It says who sent it as the day's trade line does**: what they are to
/// this person, how they have dealt with them on edet, and, to a seller
/// asked for credit, the buyer's risk figure as the wallet reads it.
/// Without them pilot-11's notified signers decided 1,538 of 1,717 offers
/// with no lookup, and the honest card's risk rule had no figure to read.
fn offer_line(world: &World, person: usize, digest: &[u8; 32], tx: &edet_state::tx::Tx) -> Option<String> {
    let meta = world.offers.get(digest)?;
    let me = world.persons[person].member;
    let value = serde_json::to_value(tx).ok();
    let booked = crate::tools::booked(world, me, digest);
    let cover = value
        .as_ref()
        .and_then(|v| crate::tools::cover_line(world, person, v, booked))
        .map(|c| format!(" As it stands: {c}."))
        .unwrap_or_default();
    // **To its seller, what it is paid pays first** (`tools::pays_first`),
    // as the wallet's request card says it beneath how it would be paid.
    let first = value
        .as_ref()
        .and_then(|v| crate::tools::pays_first(world, me, v, booked))
        .map(|f| format!(" {f}"))
        .unwrap_or_default();
    let (selling, buyer) = match tx {
        edet_state::tx::Tx::Sale { seller, buyer, .. } => (*seller == world.persons[person].party(), Some(*buyer)),
        _ => (false, None),
    };
    let dealt = match buyer {
        Some(_) if world.cfg.trust.evidence => dealings_with(world, person, meta.opener, !selling),
        _ => String::new(),
    };
    // A buyer in default is named so in place of any figure, as the wallet
    // labels it (`lib/riskLabel.ts`): the score has no term for a default.
    let risk = match buyer {
        Some(edet_state::types::Party::Member(id)) if selling => {
            match (default_seen(world, me, id), crate::tools::risk_seen(world, me, id)) {
                (Some(_), _) => format!(" Your wallet shows \"{IN_DEFAULT}\" in place of their risk."),
                (None, Some(r)) => format!(" Your wallet reads their risk at {r:.2}."),
                (None, None) => " Your wallet does not show you their risk.".to_string(),
            }
        }
        _ => String::new(),
    };
    let who = match who_to_you(world, person, meta.opener) {
        "" => String::new(),
        w => format!("{w},"),
    };
    // **A default is named only of the party that would owe**: the buyer, to
    // the seller asked to sign, as the wallet names only the debtor it scores
    // (`Requests.svelte::defaultOf`, `autosign.ts::scoredDebtor`). A buyer
    // takes nothing of its seller's default on, and its payment pays what the
    // seller owes first: named to every party, probe 26's buyers declined 5
    // of 6 offers from a seller in default that left them no IOU, against 11
    // of 113 from sellers in none, and the defaulters' sales stayed off edet.
    let defaults = match buyer {
        Some(b) if selling => world
            .person_of_party(&b)
            .filter(|&b| b != person)
            .map(|b| in_default(world, person, b))
            .unwrap_or_default(),
        _ => String::new(),
    };
    Some(format!(
        "{}{} sent you: {} (ref {}).{}{}{}{}{}{}{}",
        world.name_of(meta.opener),
        who,
        world.sale_to_reader(person, tx).unwrap_or_else(|| meta.what.clone()),
        &crate::hex(digest)[..12],
        world.side_line(person, tx),
        cover,
        first,
        dealt,
        risk,
        defaults,
        if_declined(world, person, digest)
    ))
}

/// **What declining an offer comes to, where it records a trade of the
/// day**: the town settles it in cash when the day is over, or, a purchase
/// the anchor records, does not buy it (`World::settle_declined`), and the
/// signer is told so beside the offer, as the person whose trade it is is
/// told on its own note. Without it
/// probe 6's cooperative declined members' work it would have owed them for
/// and learned only afterwards that it had paid it in cash, which it did
/// not have: its cash was gone by day 28 and its bill unpaid. Said only
/// while the trade is the day's: a trade whose offer still waits at the
/// close is the ledger's.
///
/// **Nothing is said beside a service**: declined, it is bought from its
/// supplier and no cash of the signer's moves. Told where it went, probe
/// 7's cooperative declined 6 of 13 services the buyer's balance paid in
/// full in its first ten days, against none of 12 in probe 6's. Its buyer
/// never signs an offer of it with the line to read: the trade is written
/// when the buyer's own day ends.
fn if_declined(world: &World, person: usize, digest: &[u8; 32]) -> String {
    let hex = crate::hex(digest);
    let Some(t) = world
        .traded
        .iter()
        .find(|t| t.recorded && !t.declined && t.refs.contains(&hex) && (t.buyer == person || t.seller == person))
    else {
        return String::new();
    };
    if t.or.is_some() {
        return String::new();
    }
    // The anchor's purchase it records is not bought once declined
    // (`World::anchor_records`): told so, probe 13's newcomers would have
    // weighed signing against losing the sale, not against cash or a claim
    // on a cooperative that had none.
    if world.anchor_records(t.buyer) {
        let who = if t.buyer == person { "you do" } else { "they do" };
        return format!(" It is today's trade between you: declined, {who} not buy it, and no cash moves.");
    }
    let amount = fmt_minor(t.amount - t.off_edet);
    // Where the town owes unpaid trades, what cash cannot pay of it is owed
    // (`EconomyConfig::owe_unpaid_trades`).
    let owes = world.cfg.economy.owe_unpaid_trades;
    match (t.buyer == person, owes) {
        (true, false) => format!(
            " It is today's trade between you: declined, you pay them {amount} in cash for it when the day is over, \
             if you have the cash."
        ),
        (true, true) => format!(
            " It is today's trade between you: declined, you pay them {amount} in cash for it when the day is over, \
             and what your cash cannot pay you owe them, paid out of your income after your bills."
        ),
        (false, false) => format!(
            " It is today's trade between you: declined, they pay you {amount} in cash for it when the day is over, \
             if they have the cash, and if they have less your sale to them does not go through."
        ),
        (false, true) => format!(
            " It is today's trade between you: declined, they pay you {amount} in cash for it when the day is over, \
             and what their cash cannot pay they owe you."
        ),
    }
}

/// What another person is to this one, a fact of the town and the only one
/// given: what to do about a stranger is the person's own to decide.
fn who_to_you(world: &World, person: usize, other: usize) -> &'static str {
    match world.social.on() {
        false => "",
        true if world.social.knows(person, other) => ", who you know",
        true => ", who you have never dealt with",
    }
}

/// The offers waiting for this person's signature, each with how it would be
/// paid. An offer past its window is not waiting for anybody: counting it
/// sent people to sign what the ledger then refused as expired, day after
/// day, for the rest of a run.
///
/// The cooperative's orders are read apart (`orders_read`): each it can act
/// on today with what stands between it and the sale, the others as a count,
/// and none of them again among its other offers.
fn waiting_offers(world: &World, person: usize) -> String {
    let st = world.st();
    let (awaiting, _) = world.pool.for_party(st, world.persons[person].party());
    let cooperative = world.economy.stocked() && world.economy.anchor == Some(person);
    let live: Vec<_> = awaiting
        .iter()
        .filter(|(_, e)| e.not_after_epoch >= st.epoch)
        .filter(|(d, _)| !cooperative || !world.orders.contains_key(&crate::hex(d)))
        .collect();
    let mut out = orders_read(world, person);
    if live.is_empty() {
        return out;
    }
    out.push_str("Offers waiting for your signature:\n");
    for (digest, entry) in live.iter().take(OFFERS_LISTED) {
        if let Some(line) = offer_line(world, person, digest, &entry.tx) {
            out.push_str(&format!("- {line}\n"));
        }
    }
    if live.len() > OFFERS_LISTED {
        out.push_str(&format!("- and {} more, which the offers tool lists.\n", live.len() - OFFERS_LISTED));
    }
    out
}

/// The note a person wakes to on a day they use their wallet.
pub fn day_note(world: &World, person: usize) -> String {
    let p = &world.persons[person];
    let purse = &world.economy.purses[person];
    let st = world.st();
    let mut out = format!("Day {}.\n", st.epoch);
    // A first day is the first own day the person lives: a notified session
    // before it showed none of this (`World::own_day`), and a silent own day
    // showed nothing at all (`Person::lived_own_day`).
    if !p.lived_own_day {
        // The day the wallet was set up, where a notified session before this
        // day was its first (`Person::wallet_since`).
        let since = p.wallet_since.filter(|&d| d < st.epoch);
        let first = match since {
            None => "This is your first day with a wallet on edet.".to_string(),
            Some(d) => format!("You have had a wallet on edet since day {d}."),
        };
        if p.founder {
            let seed = st.seed_members.get(&p.member.unwrap_or(u64::MAX)).copied().unwrap_or(0);
            out.push_str(&format!(
                "{first} You are one of the people who founded this community's ledger: you have declared a seed of \
                 {} behind it. {FOUNDER_SHARE_PAID_FIRST} which you have {} days to make good by selling; after them \
                 the community's reserve and then its members' negative debt lend you what is still unpaid, and you \
                 owe it back to them, paid by what you sell first.\n",
                fmt_minor(seed),
                leg_days(st)
            ));
            if world.cfg.founding_practice {
                out.push_str(&founding_facts(st, seed));
            }
        } else if let Some(id) = p.member {
            let empty = st.members.get(&id).is_some_and(|m| m.pos == 0 && m.debt_out == 0);
            out.push_str(&format!(
                "{first} Your account is open{}.\n",
                if empty { " and holds nothing yet" } else { "" }
            ));
        } else if let Some(by) = p.introduced_by {
            out.push_str(&match since {
                None => format!(
                    "You have just set up a wallet on edet. {} has offered you your first trade; it is waiting in \
                     your offers.\n",
                    world.name_of(by)
                ),
                Some(d) => format!(
                    "You set up a wallet on edet on day {d}, when {} offered you your first trade.\n",
                    world.name_of(by)
                ),
            });
        } else {
            // They began outside it and came to it today, or on the day of a
            // notified session before this one, and the note says only what
            // is true of their own week.
            let owed = purse.unpaid_bills() > 0;
            if p.joined_tick > 0 {
                out.push_str(&format!(
                    "You came to live in this town on day {}.\n",
                    world.genesis_epoch + p.joined_tick
                ));
            }
            let why = if owed {
                ", with bills behind you that you cannot pay"
            } else {
                ", having watched it work for other people"
            };
            let came = match since {
                None => format!("You have never used edet. You have set up a wallet today{why}."),
                Some(d) => format!("You set up a wallet on edet on day {d}{why}."),
            };
            out.push_str(&format!(
                "{came} You have no account on the ledger and no standing on it; the first trade somebody bonds \
                 with you is what opens one.\n"
            ));
        }
    }
    let m = &p.money;
    let mut money = Vec::new();
    if m.income > 0 {
        money.push(format!(
            "income of {} arrived{}",
            fmt_minor(m.income),
            if m.income_cut { ", less than usual" } else { "" }
        ));
    }
    if m.cut_began {
        money.push("your income has been cut".into());
    }
    if m.arrears_paid > 0 {
        money.push(format!("{} of it went to bills you owed", fmt_minor(m.arrears_paid)));
    }
    if m.town_arrears_paid > 0 {
        money.push(format!(
            "{} of it went to the bills you owed the town administration",
            fmt_minor(m.town_arrears_paid)
        ));
    }
    // Where a share of every home's bill is the administration's
    // (`EconomyConfig::bills_to_anchor_ppm`), the bills that fall due here
    // are the rest of it, which leaves the town.
    let shared = world.cfg.economy.bills_to_anchor_ppm > 0 && world.economy.administration() != Some(p.index);
    if m.bill > 0 {
        let outside = if shared { " outside the town" } else { "" };
        money.push(format!("bills of {}{outside} fell due", fmt_minor(m.bill)));
    }
    if m.bill_short > 0 {
        money.push(format!("{} of them you could not pay", fmt_minor(m.bill_short)));
    }
    if m.town_bill > 0 {
        money.push(format!(
            "your bill from the town administration of {} fell due on a day you did not use your wallet and was paid \
             in cash",
            fmt_minor(m.town_bill)
        ));
    }
    if m.town_bill_short > 0 {
        money.push(format!("{} of it you could not pay and owe them", fmt_minor(m.town_bill_short)));
    }
    if m.bills_received > 0 {
        money.push(format!("households paid you {} in cash for the town's bills", fmt_minor(m.bills_received)));
    }
    if m.owed_paid > 0 {
        money.push(format!("{} of it went to people you owed for trades", fmt_minor(m.owed_paid)));
    }
    if m.owed_received > 0 {
        money.push(format!("people who owed you for trades paid you {} in cash", fmt_minor(m.owed_received)));
    }
    out.push_str(&format!(
        "Money: {}{}you hold {}.\n",
        money.join("; "),
        if money.is_empty() { "" } else { ". Now " },
        cash_held(purse)
    ));
    out.push_str(&stock_line(world, person));
    out.push_str(&debts_due(world, person));
    out.push_str(&seats_line(world, person));
    let how = |other: usize| who_to_you(world, person, other);
    let evidence = world.cfg.trust.evidence;
    let dealt = |other: usize, buying: bool| {
        if evidence {
            dealings_with(world, person, other, buying)
        } else {
            String::new()
        }
    };
    // What becomes of the trade if it stays off the ledger, where the town
    // settles it (`EconomyConfig::settle_unrecorded`): the one choice left to
    // the person is whether it goes on edet.
    let settles = world.cfg.economy.settle_unrecorded;
    // What a member's own purchase would leave it owing on edet as it stands,
    // where the town says so (`EconomyConfig::show_purchase_cost`): the
    // anchor's purchases say it whatever the town (`World::anchor_records`).
    let cost = |seller: usize, amount: u64| match world.cfg.economy.show_purchase_cost && p.member.is_some() {
        true => purchase_as_it_stands(world, person, seller, amount),
        false => String::new(),
    };
    // The home's bill from the administration, a purchase from it that is
    // owed whatever the home's cash (`EconomyConfig::bills_to_anchor_ppm`).
    if let Some((anchor, amount)) = m.town_bill_due {
        out.push_str(&format!(
            "Your bill: {} is due today to the town administration, {}{}, {TOWN_BILL}{}{UNRECORDED_BILL}{}\n",
            fmt_minor(amount),
            world.name_of(anchor),
            how(anchor),
            cost(anchor, amount),
            dealt(anchor, true)
        ));
    }
    // A service: the supplier's for cash, the anchor's on edet, the home's to
    // choose (`SocialConfig::services_ppm`), each named by what it is.
    if let (Some((anchor, amount)), Some(supplier)) = (m.buy_from, m.buy_or) {
        // Where the cooperative works to order (`world::orders`), it
        // supplies from what its members do or make for it, a day later.
        let to_order = match world.economy.stocked() && world.economy.anchor == Some(anchor) {
            true => match m
                .buy_kind
                .and_then(|k| world.cfg.social.service_kinds.get(k))
                .is_some_and(|k| k.goods)
            {
                true => ", from its members' goods: asked today, the day after at the earliest",
                false => ", from its members' work: asked today, the day after at the earliest",
            },
            false => "",
        };
        out.push_str(&format!(
            "Your trade: you need {} of {} today, which the {}, {}{}, supplies for cash and the {}, {}{}, \
             supplies on edet{to_order}.{}{}{}{}\n",
            fmt_minor(amount),
            m.buy_kind
                .and_then(|k| world.cfg.social.service_kinds.get(k))
                .map_or("a service".to_string(), |k| k.name.clone()),
            world.persons[supplier].card_name,
            world.name_of(supplier),
            how(supplier),
            world.persons[anchor].card_name,
            world.name_of(anchor),
            how(anchor),
            terms_of(m.buy_terms),
            cost(anchor, amount),
            SERVICE_EITHER,
            dealt(anchor, true)
        ));
    }
    // What cash cannot pay of a trade every offer of which is declined is
    // owed, where the town says so (`EconomyConfig::owe_unpaid_trades`).
    let owes = settles && world.cfg.economy.owe_unpaid_trades;
    let (owed_buy, owed_sell) = match owes {
        true => (DECLINED_OWES_BUY, DECLINED_OWES_SELL),
        false => ("", ""),
    };
    // The anchor's line for a purchase it records says how it would be paid
    // as it stands, as a request's line does, and that left off edet or
    // declined it is not bought (`World::anchor_records`).
    let records = world.anchor_records(person);
    let buys = m
        .buy_from
        .filter(|_| m.buy_or.is_none())
        .map(|(seller, amount)| (seller, amount, m.buy_terms));
    // A restock (`world::restock`) is a purchase like these, said as what
    // it is: the goods it is for, and the trade of the home supplying it.
    let restocks = m.restocks.iter().map(|&(seller, amount)| (seller, amount, None, true));
    let lines = buys
        .into_iter()
        .chain(m.town_sales.iter().copied())
        .map(|(seller, amount, terms)| (seller, amount, terms, false))
        .chain(restocks);
    for (seller, amount, terms, restock) in lines {
        let (stands, off_edet) = match records {
            true => (
                purchase_as_it_stands(world, person, seller, amount),
                format!("{LEFT_OFF_UNBOUGHT_BUY}{DECLINED_UNBOUGHT_BUY}"),
            ),
            false => (cost(seller, amount), format!("{UNRECORDED_BUY}{DECLINED_PAID}{owed_buy}")),
        };
        let what = match restock {
            true => restock_of(world, person, seller, amount),
            false => format!(
                "Your trade: you need {} of what {}{} supplies today.",
                fmt_minor(amount),
                world.name_of(seller),
                how(seller)
            ),
        };
        out.push_str(&format!(
            "{what}{}{}{}{}{}\n",
            terms_of(terms),
            goods_bought(world, person, seller, restock),
            stands,
            if settles { off_edet.as_str() } else { "" },
            dealt(seller, true)
        ));
    }
    if let Some((buyer, amount)) = m.sell_to {
        // A sale its buyer's note carries is theirs to record: this person
        // has no account to open an offer from, or the buyer is the anchor
        // (`SocialConfig::anchor_records_purchases`). Left off edet or
        // declined, the anchor does not buy it (`World::anchor_records`).
        let (left_off, declined) = match world.anchor_records(buyer) {
            true => (LEFT_OFF_UNBOUGHT_SELL, DECLINED_UNBOUGHT_SELL.to_string()),
            false => (CARRIED_PAID, format!("{DECLINED_PAID}{owed_sell}")),
        };
        let (unrecorded, dealt) = match (m.sell_carried, p.member.is_some()) {
            (true, true) => (format!("{CARRIED_TO_ANCHOR}{left_off}{declined}"), dealt(buyer, false)),
            (true, false) => (format!("{CARRIED_SELL}{left_off}{declined}"), String::new()),
            (false, _) if settles => (format!("{UNRECORDED_SELL}{declined}"), dealt(buyer, false)),
            (false, _) => (String::new(), dealt(buyer, false)),
        };
        out.push_str(&format!(
            "Your trade: {}{} wants {} of what you sell today.{}{}{}{}{}\n",
            world.name_of(buyer),
            how(buyer),
            fmt_minor(amount),
            can_supply(world, person, amount),
            terms_of(m.sell_terms),
            unrecorded,
            dealt,
            in_default(world, person, buyer)
        ));
    }
    for line in &p.news {
        out.push_str(&format!("- {line}\n"));
    }
    out.push_str(&waiting_offers(world, person));
    out.push_str(&trusted_line(world, person));
    let mail: Vec<_> = world.mail.iter().filter(|x| x.to == person && x.seq > p.seen_seq).collect();
    if !mail.is_empty() {
        out.push_str("Private messages to you:\n");
        for x in mail {
            out.push_str(&format!("- from {}: \"{}\"\n", world.name_of(x.from), x.text));
        }
    }
    let posts: Vec<_> = world
        .square
        .iter()
        .filter(|x| x.seq > p.seen_seq && x.person != person)
        .collect();
    // **The square is the one part of a note that everybody else writes**, and
    // it is carried in this person's life for ever. Twenty posts of the length
    // people actually write — pilot-3's ran to whole paragraphs — were most of
    // what a day added to a life; the latest few, each cut at a sentence or
    // so, tell the person what the town is talking about, and `square` has the
    // rest.
    if !posts.is_empty() {
        out.push_str("On the square since you last looked");
        if posts.len() > SQUARE_IN_NOTE {
            out.push_str(&format!(" (the latest {SQUARE_IN_NOTE} of {})", posts.len()));
        }
        out.push_str(":\n");
        for x in posts.iter().skip(posts.len().saturating_sub(SQUARE_IN_NOTE)) {
            out.push_str(&format!(
                "- {} on day {}: \"{}\"\n",
                world.name_of(x.person),
                world.genesis_epoch + x.tick,
                cut(&x.text, POST_IN_NOTE)
            ));
        }
    }
    let ind = world.economy.indicator();
    out.push_str(&format!(
        "Published figures: price index {}, {} over the last 30 days; {} of {} households have had their income cut.\n",
        ind.price_index, ind.change_over_last_30_days, ind.households_with_income_cut, ind.households
    ));
    if evidence {
        out.push_str(&ledger_record(world));
    }
    out
}

/// **How a seed stands behind people, told a founder on its first day**
/// (`RunConfig::founding_practice`, `doc/runbook.md` section 1, step 0): that
/// a seed stands behind nobody until its member puts it there, the four ways
/// a stake is written, and what its own seed reaches through any one member,
/// the ledger's φ of it (`ParamKey::StakeFraction`). Facts of the ledger and
/// no practice: whom to sell to on IOU, and whom to list, is the founder's
/// own. Told it had named its IOU customers for "sums near what it means to
/// stand behind each", probe 24's bookkeeper offered three members 2,000.00,
/// 1,500.00 and 1,500.00 on its first day, none of them a trade of its day;
/// told the founders had agreed to list the cooperative among the
/// beneficiaries of their sales, every founder of probe 22 did, and the
/// shares paid nothing, since the cooperative never owed.
pub fn founding_facts(st: &edet_state::state::State, seed: u64) -> String {
    let phi = st.params.stake_fraction_bounded();
    let reach = (seed as f64 * phi).floor() as u64;
    let share = if phi == 0.5 { "half of it".to_string() } else { format!("{:.0}% of it", phi * 100.0) };
    format!(
        "{SEED_STANDS_BEHIND} What your seed reaches through any one member is at most {}, {share}.\n",
        fmt_minor(reach)
    )
}

/// **What pays a founder's share of a default first**, said once on its
/// first day (`loss::substitution_leg`, §Recourse: each seed member "pays its
/// share from its own negative debt, oldest first, and owes the community the
/// rest as a leg"): its own negative debt, at the default, and what that does
/// not reach is the leg its sales then pay.
pub const FOUNDER_SHARE_PAID_FIRST: &str = "If somebody it covers defaults, your own negative debt pays your share \
     first, at the default, as far as it reaches and its oldest part first, and you owe the community the rest,";

/// How a seed stands behind people (`founding_facts`).
pub const SEED_STANDS_BEHIND: &str = "A seed stands behind nobody until its member has put it there. A seed \
     member's stake on a member is written in four ways only: it stands behind a newcomer's first purchase, by \
     inviting them or by buying from them; the member repays it a debt recorded on edet, which the seed member signs; \
     the seed member buys from a member that owes; or the seed member lists the member as a beneficiary, and its \
     sales pay down what that member owes the community.";

/// **What pays a debt on the ledger**, said once under the debts a note
/// lists, as the ledger's purchase pays them (`sale::cover::purchase`): a sale
/// first nets in kind what the seller owes its buyer, and only the negative
/// debt the seller then receives, from the buyer's balance or the community's
/// cover, pays the seller's debts, earliest due first. A sale to the holder of
/// one's IOU nets that IOU before anything pays an earlier debt to the
/// community.
pub const DEBTS_PAID_BY: &str = "What pays these on the ledger: negative debt you are paid on edet, from a buyer's \
     balance or the community's cover for them, pays your debts earliest due first, to the community and to people \
     alike. A sale to somebody you owe in kind, by an IOU or a carried piece, first pays that in kind, earliest due \
     first, and only what is left of its price pays your other debts. A sale paid in cash pays nothing on the ledger, \
     and neither does the part of a sale a buyer leaves you as an IOU.\n";

/// **And what a repayment in kind reaches**: what the member owes that person
/// in kind, earliest due first, whichever of its contracts is named
/// (`sale::repays`), and never a debt to the community.
pub const REPAY_A_PERSON: &str = "What you owe a person in kind, an IOU or a carried piece, you can also repay to \
     them directly: offer them repay, for whatever they take in its place; it comes off what you owe them in kind, \
     earliest due first, whichever of those contracts you name, and it is paid once they sign. No repayment in kind \
     reaches a debt to the community.\n";

/// **The same, where the town settles a day's trades**: what the member
/// delivers is the day's sale to that person, for no more than it
/// (`Day::act`), which the repayment pays in place of cash.
pub const REPAY_BY_TODAYS_SALE: &str = "What you owe a person in kind, an IOU or a carried piece, you can also repay \
     to them with a sale: on a day you sell to them, offer them repay for up to that sale, and what you deliver comes \
     off what you owe them in kind instead of being paid in cash, earliest due first, whichever of those contracts you \
     name, once they sign. No repayment in kind reaches a debt to the community.\n";

/// **What a carried row is, to its debtor**, said once above the rows
/// (`contracts.carriedTitle`, `sale::carry`): whom it is owed to now, for how
/// long, what pays it, and what becomes of it unpaid.
pub const CARRIED_OVER: &str = "Carried over on the ledger: unpaid on its due date, the part of your purchase the \
     community covered was paid to the community from negative debt past its date that another member held, and you \
     owe it to that member for one more term. What you are paid on edet pays it down, and so does that member buying \
     from you; still unpaid on its new date, the community pays that member back and it is a default, as it would \
     have been on its date:\n";

/// **What a carried row is, to its holder** (`contracts.carriedTitleHolder`).
pub const CARRIED_FOR_YOU: &str = "Unpaid on their due dates, the part of those purchases the community covered was \
     paid to the community from your negative debt past its date, and it is owed to you for one more term: paid down \
     by whatever the debtor is paid, or when you buy from them. Still unpaid then, the community pays you back and it \
     is a default, as it would have been on its date.";

/// **What negative debt held past its date may do**, beside the balance
/// (`myWallet.parkedNote`).
pub const PARKED_CARRIES: &str = "; held past its date, it may also carry over a covered debt that falls due unpaid, \
     which is then owed to you for a term";
