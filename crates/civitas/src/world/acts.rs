//! Applying a person's acts to the world: composing and offering, signing and completing, declining, and the
//! standing instructions that fire.

use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::{ContractStatus, Key, MemberId, Party};
use edet_swarm::driver::epochs;
use edet_swarm::intent::compose;
use edet_swarm::keys::fresh_key;
use edet_view::pending::{Completed, PendingSignReq, SignOutcome};

use crate::acts::{Act, ActResult, Ask, Instruction};
use crate::config::Tier;
use crate::{fmt_minor, hex, unhex};

use super::orders::Leg;
use super::people::{describe_ask, person_placeholder, same_act, tx_amount_minor};
use super::stock::Of;
use super::{
    Found, Mail, OfferMeta, Person, Said, Session, World, BILL_SETTLES, SIDE_BUYING, SIDE_SELLING,
    TRADE_AND_BILL_SETTLE, TRADE_CARRIED, TRADE_SETTLES,
};

impl World {
    pub fn write_card(&mut self, person: usize, name: &str, card: &str, tier: Tier) {
        let p = &mut self.persons[person];
        p.card_name = name.to_string();
        p.card = Some(card.to_string());
        p.tier = Some(tier);
    }

    // ----------------------------------------------------------- the acts --

    /// Apply one act, by one person. Every refusal is a result, never an error:
    /// a person may try anything, and what the world says is the finding.
    pub fn run_act(&mut self, tick: u64, person: usize, act: &Act) -> ActResult {
        match act {
            Act::Offer { ask, required, nonce, not_after_epoch, newcomer } => {
                self.offer(tick, person, ask, required, nonce, *not_after_epoch, *newcomer)
            }
            Act::Solo { ask } => self.solo(person, ask),
            Act::Sign { digest } => self.sign(tick, person, digest),
            Act::Decline { digest } => self.decline(person, digest),
            // A party of the day's trades is paid by the town when the day
            // ends; in a notified session the day's trades are not the
            // session's (`World::session_trades`), and a payment is one.
            Act::PayCash { to, .. }
                if self.cfg.economy.settle_unrecorded
                    && self.session_trades(tick, person).iter().any(|t| t.other == *to) =>
            {
                let with = |bill: bool| {
                    self.session_trades(tick, person)
                        .iter()
                        .any(|t| t.other == *to && t.bill == bill)
                };
                let reason = match (with(false), with(true)) {
                    (true, false) => TRADE_SETTLES,
                    (false, _) => BILL_SETTLES,
                    (true, true) => TRADE_AND_BILL_SETTLE,
                };
                ActResult::Rejected { reason: reason.into() }
            }
            Act::PayCash { to, .. } if self.own_day(tick, person) && self.carried_buyer(person) == Some(*to) => {
                ActResult::Rejected { reason: TRADE_CARRIED.into() }
            }
            Act::PayCash { to, amount_minor, note } => match self.economy.pay(person, *to, *amount_minor) {
                Ok(()) => {
                    self.social.deal_in_cash(person, *to);
                    let line = format!(
                        "{} paid you {} in cash{}",
                        self.name_of(person),
                        fmt_minor(*amount_minor),
                        if note.is_empty() { String::new() } else { format!(": \"{note}\"") }
                    );
                    self.persons[*to].news.push(line);
                    ActResult::Paid
                }
                Err(r) => ActResult::Rejected { reason: r.into() },
            },
            Act::Post { text } => {
                self.seq += 1;
                self.square.push(Said { seq: self.seq, tick, person, text: text.clone() });
                ActResult::Said
            }
            Act::Message { to, text } => {
                if *to >= self.persons.len() || *to == person {
                    return ActResult::Rejected { reason: "no such recipient".into() };
                }
                self.seq += 1;
                self.mail
                    .push(Mail { seq: self.seq, tick, from: person, to: *to, text: text.clone() });
                ActResult::Said
            }
            Act::Diary { .. } => ActResult::Said,
            Act::SetInstruction { instruction } => match self.check_instruction(person, instruction) {
                Ok(()) => {
                    let id = self.next_instruction;
                    self.next_instruction += 1;
                    self.instructions.insert(id, (person, instruction.clone()));
                    ActResult::InstructionSet { id }
                }
                Err(reason) => ActResult::Rejected { reason },
            },
            Act::RevokeInstruction { id } => match self.instructions.get(id) {
                Some((owner, _)) if *owner == person => {
                    self.instructions.remove(id);
                    ActResult::InstructionRevoked { id: *id }
                }
                _ => ActResult::Rejected { reason: "you have no instruction with that number".into() },
            },
        }
    }

    fn check_instruction(&self, person: usize, i: &Instruction) -> Result<(), String> {
        let me = self.persons[person].member.ok_or("you have no account yet")?;
        match i {
            Instruction::AcceptFrom { member, .. } => {
                if self.st().members.contains_key(member) && *member != me {
                    Ok(())
                } else {
                    Err(format!("there is no other member {member}"))
                }
            }
        }
    }

    /// The transaction an ask composes to from this member: the one door, with
    /// the keys it already holds and the members it must ask.
    pub fn compose(&self, member: MemberId, ask: &Ask) -> edet_swarm::intent::Composed {
        // A person named by index is named to the ledger by their key. An
        // index nobody has names nobody: `offer` refuses it before this runs.
        let key_of = |i: usize| self.persons.get(i).map_or([0u8; 32], |p| p.key);
        compose(self.st(), &self.seats, member, &ask.intent(&key_of))
    }

    /// An ask as this world names its parties: a person with no account by
    /// their address, since that is the one name the town has for them.
    pub fn describe(&self, ask: &Ask) -> String {
        match ask.person() {
            Some(i) => describe_ask(ask).replace(&person_placeholder(i), &self.name_of(i)),
            None => describe_ask(ask),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn offer(
        &mut self,
        tick: u64,
        person: usize,
        ask: &Ask,
        required: &[Party],
        nonce: &str,
        not_after_epoch: u64,
        newcomer: Option<usize>,
    ) -> ActResult {
        let Some(member) = self.persons[person].member else {
            return ActResult::Rejected { reason: "you have no account yet".into() };
        };
        let Some(nonce) = unhex::<16>(nonce) else { return ActResult::Rejected { reason: "a malformed offer".into() } };
        if let Some((owner, n)) = ask.newcomer() {
            if owner != person || n != self.persons[person].minted || newcomer != Some(self.persons.len()) {
                return ActResult::Rejected { reason: "that newcomer is not yours to introduce".into() };
            }
        }
        // A neighbour named by address is seated by this trade, so they must
        // be somebody, not the offerer, and still without a row when the day
        // applies: another member may have seated them since the morning.
        if let Some(i) = ask.person() {
            match self.persons.get(i) {
                Some(p) if i != person && p.member.is_none() => {}
                Some(p) if p.member.is_some() => {
                    return ActResult::Rejected {
                        reason: format!("{} has an account now: name them by member number", self.name_of(i)),
                    }
                }
                _ => return ActResult::Rejected { reason: "no such neighbour".into() },
            }
        }
        let key = self.persons[person].key;
        let composed = self.compose(member, ask);
        let tx = composed.tx;
        let req = PendingSignReq {
            tx: tx.clone(),
            nonce,
            not_after_epoch,
            required: required.to_vec(),
            min_sigs: required.len(),
            signer: key,
            signature: Vec::new(),
            invite: None,
        };
        let scheme = Session { signer: key };
        let Some(digest) = edet_view::pending::request_digest(&scheme, self.st(), &req) else {
            return ActResult::Rejected { reason: "the transaction does not encode".into() };
        };
        if let Some(reason) = self.unsupplied(person, &digest, &req) {
            return ActResult::Rejected { reason };
        }
        let now = epochs(self.st().epoch);
        match self.pool.sign(&scheme, &self.d.0.st, req, now) {
            SignOutcome::Recorded { .. } => {
                if let (Some(idx), Some((owner, n))) = (newcomer, ask.newcomer()) {
                    self.introduce(tick, idx, owner, n);
                }
                // **An offer is listed only while it can be signed**: a note
                // reads the pool (`prompt::day_note`'s waiting offers, the
                // notified note), never a line of news, which outlives the
                // offer it names once that is signed, declined or lapsed.
                self.offers
                    .insert(digest, OfferMeta { opener: person, what: self.describe(ask) });
                ActResult::Opened { digest: hex(&digest) }
            }
            SignOutcome::Complete(done) => self.complete(person, digest, *done),
            SignOutcome::Rejected(reason) => ActResult::Rejected { reason: reason.into() },
        }
    }

    /// **Which side of a sale a key with no account is on**: selling, how it
    /// would be paid is the payment line beside it, as the key's wallet shows
    /// it with the request (`tools::cover_line`); buying, what signing does
    /// (`pendingWallet.buying`). Empty for a member, whose wallet shows the
    /// terms with the request, and for anything but a sale.
    pub fn side_line(&self, person: usize, tx: &Tx) -> &'static str {
        let p = &self.persons[person];
        let Tx::Sale { seller, buyer, .. } = tx else { return "" };
        if p.member.is_some() {
            return "";
        }
        match (*seller == Party::Key(p.key), *buyer == Party::Key(p.key)) {
            (true, _) => SIDE_SELLING,
            (_, true) => SIDE_BUYING,
            _ => "",
        }
    }

    /// A newcomer is a person from the moment somebody offers them a first
    /// trade: a key, a household, and a card to be written before their first
    /// day.
    fn introduce(&mut self, tick: u64, index: usize, owner: usize, n: u32) {
        let key = fresh_key(owner, n);
        self.persons[owner].minted += 1;
        self.social.grow();
        self.social.meet(owner, index);
        self.by_key.insert(key, index);
        // A newcomer's card is written during the run and names nothing the
        // table knows, so their household is the town's own base.
        self.economy.open_purse(index, &crate::config::Household::default());
        self.persons.push(Person {
            index,
            key,
            member: None,
            founder: false,
            anchor: false,
            supplier: false,
            card_name: String::new(),
            card: None,
            tier: None,
            joined_tick: tick,
            introduced_by: Some(owner),
            minted: 0,
            last_day: None,
            last_own_day: None,
            lived_own_day: false,
            wallet_since: None,
            retired: None,
            seen_seq: self.seq,
            news: Vec::new(),
            money: Default::default(),
        });
    }

    fn solo(&mut self, person: usize, ask: &Ask) -> ActResult {
        let Some(member) = self.persons[person].member else {
            return ActResult::Rejected { reason: "you have no account yet".into() };
        };
        let composed = self.compose(member, ask);
        if !composed.asks.is_empty() {
            return ActResult::Rejected { reason: "this needs somebody else's signature: send it as an offer".into() };
        }
        if let Some(reason) = self.short_of(person, &composed.tx, None, None) {
            return ActResult::Rejected { reason };
        }
        let what = ask.name().to_string();
        self.submit(Some(person), &what, composed.tx, composed.signers, 0, None, None)
    }

    fn sign(&mut self, tick: u64, person: usize, digest: &str) -> ActResult {
        let Some(d) = unhex::<32>(digest) else { return ActResult::Rejected { reason: "no such offer".into() } };
        let party = self.persons[person].party();
        let key = self.persons[person].key;
        let (awaiting, _) = self.pool.for_party(&self.d.0.st, party);
        let Some((_, entry)) = awaiting.into_iter().find(|(x, _)| *x == d) else {
            return ActResult::Rejected { reason: "no offer with that reference is waiting for you".into() };
        };
        let req = PendingSignReq {
            tx: entry.tx.clone(),
            nonce: entry.nonce,
            not_after_epoch: entry.not_after_epoch,
            required: entry.required.clone(),
            min_sigs: entry.min_sigs,
            signer: key,
            signature: Vec::new(),
            invite: None,
        };
        if let Some(reason) = self.unsupplied(person, &d, &req) {
            if self.economy.anchor == Some(person) && self.orders.contains_key(digest) {
                self.kept_signs.insert(digest.to_string());
                return ActResult::Kept { digest: digest.to_string() };
            }
            return ActResult::Rejected { reason };
        }
        let now = epochs(self.st().epoch);
        let _ = tick;
        self.kept_signs.remove(digest);
        match self.pool.sign(&Session { signer: key }, &self.d.0.st, req, now) {
            SignOutcome::Recorded { .. } => ActResult::Signed { digest: digest.to_string() },
            SignOutcome::Complete(done) => self.complete(person, d, *done),
            SignOutcome::Rejected(reason) => ActResult::Rejected { reason: reason.into() },
        }
    }

    /// Every signature is in: apply the transaction.
    ///
    /// **What a sale delivers is the economy's where the town has goods and
    /// hours** (`EconomyConfig::stock`): applied, a sale, a repayment among
    /// them, draws on its seller's hours and goods, or on the cooperative's
    /// work and shelves, and fills the buyer's as `Economy::deliver` says
    /// (`submit`). In a town with money and no goods nothing moves beside it: a
    /// repayment is a sale, and the ledger's record and the creditor's
    /// signature are all a tape holds of it.
    fn complete(&mut self, person: usize, digest: [u8; 32], done: Completed) -> ActResult {
        let meta = self.offers.remove(&digest);
        let what = meta.as_ref().map(|m| m.what.clone()).unwrap_or_else(|| "an offer".into());
        let mut signers = done.signers.clone();
        signers.sort_by_key(|k| self.st().member_of_key(k).unwrap_or(MemberId::MAX));
        signers.dedup();
        let label = format!("offer:{}", what);
        let of = self.of_offer(&digest);
        let leg = self.order_leg(&digest);
        let sold = match &leg {
            Some(Leg::Sold { order }) => Some(order.clone()),
            _ => None,
        };
        let r = self.submit(Some(person), &label, done.tx.clone(), signers, done.not_after_epoch, of, leg);
        // **An order served takes its purchases with it**
        // (`World::withdraw_buys`), booked or refused: its request has left
        // the pool either way.
        if let Some(order) = sold {
            self.withdraw_buys(&order);
        }
        // A sale completing an offer that recorded a home's bill books that
        // bill (`Sale::bill`), and the offer is no longer open on it. One
        // that completes into a refusal has left the pool unbooked, and the
        // bill is paid in cash when the day closes (`settle_unbooked`).
        if let ActResult::Applied { tx_id, .. } = &r {
            if let Some(open) = self.open_bills.remove(&hex(&digest)) {
                self.book_bill(tx_id, open.day);
            }
        }
        if matches!(r, ActResult::Applied { .. }) {
            // They have dealt with each other now, whoever they were this
            // morning, and are one dealing nearer to trusting each other.
            let dealt: Vec<usize> = done.signers.iter().filter_map(|k| self.by_key.get(k).copied()).collect();
            for (n, a) in dealt.iter().enumerate() {
                for b in &dealt[n + 1..] {
                    self.social.deal(*a, *b);
                }
            }
        }
        // What a sale this completed did, as the ledger did it
        // (`World::paid_line`): the parties read what it paid, not what it
        // was meant to.
        let sale = match &r {
            ActResult::Applied { tx_id, .. } => self.sales.iter().find(|s| &s.tx_id == tx_id).cloned(),
            _ => None,
        };
        let paid = sale.as_ref().map_or(String::new(), |s| format!(". {}", self.paid_line(s)));
        self.tell_parties(&done, &format!("{what} (ref {}): {}{paid}", &hex(&digest)[..12], r.describe()), person);
        // A member the seller's support lists is told what it paid down of
        // what they owe: nobody else is (`Sale::supported`).
        if let Some(s) = sale {
            let seller = self.name_of(s.seller);
            for (p, a) in s.supported {
                let line =
                    format!("{seller}'s support paid down {} of what you owe, from a sale of theirs", fmt_minor(a));
                self.persons[p].news.push(line);
            }
        }
        r
    }

    fn tell_parties(&mut self, done: &Completed, line: &str, except: usize) {
        let mut told = Vec::new();
        for k in &done.signers {
            if let Some(&i) = self.by_key.get(k) {
                if i != except && !told.contains(&i) {
                    told.push(i);
                    self.persons[i].news.push(line.to_string());
                }
            }
        }
    }

    /// Hand a transaction to the ledger under the next id. `not_after` of zero
    /// is the widest window the ledger admits from today. **A sale it applies
    /// is delivered** (`Economy::deliver`), a repayment in kind among them,
    /// as what it is `of` where the world knows: an order's sale out of what
    /// was held for it, and the cooperative's purchase for an order held for
    /// that order (`leg`, `Economy::orders_held`).
    #[allow(clippy::too_many_arguments)]
    fn submit(
        &mut self,
        person: Option<usize>,
        what: &str,
        tx: Tx,
        signers: Vec<Key>,
        not_after: u64,
        of: Option<Of>,
        leg: Option<Leg>,
    ) -> ActResult {
        self.next_tx += 1;
        let mut id = [0u8; 32];
        id[0] = 0xA6;
        id[1..9].copy_from_slice(&self.next_tx.to_be_bytes());
        let epoch = self.st().epoch;
        let not_after = if not_after == 0 { epoch + edet_kernel::constants::MAX_TX_LIFETIME_EPOCHS } else { not_after };
        let contract_before = self.st().next_contract;
        let member_before = self.st().next_member;
        self.fold(&edet_state::codec::encode(&tx).unwrap_or_default());
        let tx_debug = format!("{tx:?}");
        let sale = self.sale_before(&tx);
        let delivery = self.sale_parties(&tx);
        let out = self.d.0.apply_raw(tx, id, not_after, &signers);
        let signer_ids: Vec<MemberId> = signers.iter().filter_map(|k| self.st().member_of_key(k)).collect();
        match out {
            Ok(()) => {
                self.fold(b"ok");
                if let Some((seller, buyer, amount)) = delivery {
                    if let Some(Leg::Sold { order }) = &leg {
                        let cost = self.economy.anchor_cost(amount);
                        self.economy.release_for(order, cost);
                    }
                    self.economy.deliver(seller, buyer, amount, of);
                    if let Some(Leg::Bought { order, of }) = &leg {
                        self.economy.hold_for(order, *of, amount);
                    }
                }
                let mut seated = Vec::new();
                for m in member_before..self.st().next_member {
                    if let Some(k) = self.st().members.get(&m).and_then(|x| x.keys.first()).copied() {
                        if let Some(&i) = self.by_key.get(&k) {
                            self.persons[i].member = Some(m);
                            self.seats.claim(m, i);
                        }
                    }
                    seated.push(m);
                }
                // Read before anything else moves the ledger: the next
                // transition may pay on the row this one booked.
                if let Some(paid) = sale.and_then(|before| self.sale_after(before, hex(&id))) {
                    self.sales.push(paid);
                }
                let contract = (self.st().next_contract > contract_before).then_some(contract_before);
                self.note_violation(person, what, &tx_debug, signer_ids);
                ActResult::Applied { tx_id: hex(&id), contract, seated }
            }
            Err(e) => {
                self.fold(format!("refused:{}", e.0).as_bytes());
                self.note_violation(person, what, &tx_debug, signer_ids);
                ActResult::Refused { code: e.0.to_string() }
            }
        }
    }

    pub(super) fn note_violation(&mut self, person: Option<usize>, act: &str, tx: &str, signers: Vec<MemberId>) {
        if self.found.is_some() {
            return;
        }
        if let Some(v) = self.d.0.violation() {
            self.found = Some(Found { person, act: act.into(), tx: tx.into(), signers, invariant: v.into() });
        }
    }

    fn decline(&mut self, person: usize, digest: &str) -> ActResult {
        let Some(d) = unhex::<32>(digest) else { return ActResult::Rejected { reason: "no such offer".into() } };
        let key = self.persons[person].key;
        if !self.pool.decline(&Session { signer: key }, &self.d.0.st, d, &key, &[]) {
            return ActResult::Rejected { reason: "no offer with that reference is yours to decline".into() };
        }
        self.declined_today.insert(hex(&d));
        if let Some(meta) = self.offers.remove(&d) {
            if meta.opener != person {
                let line =
                    format!("{} declined your offer: {} (ref {})", self.name_of(person), meta.what, &digest[..12]);
                self.persons[meta.opener].news.push(line);
            }
        }
        // **An order declined, by the cooperative or its customer, takes its
        // purchases with it** (`World::withdraw_buys`).
        self.withdraw_buys(&hex(&d));
        ActResult::Declined { digest: digest.to_string() }
    }

    /// **An order leaving the pool takes the purchases recorded for it with
    /// it** (`World::buys_for`): each one its member has not signed yet is
    /// declined by the cooperative, which opened it, so the member cannot
    /// sell it work or goods held for an order nobody waits on. An order
    /// leaves the pool served (`complete`), declined (`decline`), or with its
    /// window closed, which the next morning finds (`World::pair_orders`); a
    /// purchase recorded for it after it left goes when it is recorded
    /// (`World::mark_order`).
    pub(super) fn withdraw_buys(&mut self, order: &str) {
        let Some(anchor) = self.economy.anchor else { return };
        for bought in self.buys_for(order) {
            self.decline(anchor, &bought);
        }
    }

    // ----------------------------------------------- standing instructions --

    /// What standing instructions do at the end of a day: every waiting entry
    /// somebody's instruction accepts is signed, each applied as it is found;
    /// then each of the cooperative's kept signatures whose order what it
    /// holds for that order now covers is given (`World::kept_signs`,
    /// `Economy::supply_order`), oldest order first.
    pub fn fire_instructions(&mut self, tick: u64) -> (Vec<(usize, Act)>, Vec<ActResult>) {
        let mut fired = Vec::new();
        let mut results = Vec::new();
        for (owner, act) in self.acceptances(tick) {
            results.push(self.run_fired(tick, owner, &act));
            fired.push((owner, act));
        }
        let Some(anchor) = self.economy.anchor else { return (fired, results) };
        let mut kept: Vec<(u64, String)> = self
            .kept_signs
            .iter()
            .filter_map(|d| self.orders.get(d).map(|o| (o.day, d.clone())))
            .collect();
        kept.sort();
        for (_, digest) in kept {
            let o = &self.orders[&digest];
            if !self.order_waits(&digest) || self.economy.supply_order(&digest, o.amount).short.is_some() {
                continue;
            }
            let act = Act::Sign { digest };
            results.push(self.run_fired(tick, anchor, &act));
            fired.push((anchor, act));
        }
        (fired, results)
    }

    /// **A name's ceiling bounds what they OWE the owner, not one request**,
    /// as the wallet's trusted list does (`ui/wallet/src/lib/autosign.ts`,
    /// `policy.ts::TrustedMember`): a purchase the name opens from the owner
    /// is signed while what they already owe the owner at the owner's own
    /// risk, plus what this pass has signed them, plus this whole purchase,
    /// stays within it; a name in default is signed nothing, and an offer
    /// where the owner is not the seller is no request of theirs to judge.
    /// Per request, probe 20's cooperative carried 217.77 of one name it
    /// trusted for 100.
    fn acceptances(&self, _tick: u64) -> Vec<(usize, Act)> {
        let mut out = Vec::new();
        let st = self.st();
        let mut drawn: std::collections::BTreeMap<(usize, MemberId), u64> = Default::default();
        // What the pass has signed each owner to supply, beside what it
        // could (`EconomyConfig::stock`).
        let mut supplying: std::collections::BTreeMap<usize, u64> = Default::default();
        for (owner, i) in self.instructions.values() {
            let person = &self.persons[*owner];
            let Some(me) = person.member else { continue };
            let (awaiting, _) = self.pool.for_party(st, Party::Member(me));
            for (digest, entry) in awaiting {
                let order =
                    Some(hex(&digest)).filter(|d| Some(*owner) == self.economy.anchor && self.orders.contains_key(d));
                let accept = match i {
                    Instruction::AcceptFrom { member, max_amount_minor } => {
                        let bought = matches!(&entry.tx, Tx::Sale { seller, buyer, .. }
                            if *seller == Party::Member(me) && *buyer == Party::Member(*member));
                        let in_default = st
                            .members
                            .get(member)
                            .is_none_or(|m| m.rep.open_default > st.params.dust_minor());
                        let owed: u64 = st
                            .contracts
                            .values()
                            .filter(|c| c.creditor == me && c.debtor == *member)
                            .filter(|c| matches!(c.status, ContractStatus::Active | ContractStatus::Expired))
                            .map(|c| c.uncovered)
                            .sum();
                        let signed = drawn.get(&(*owner, *member)).copied().unwrap_or(0);
                        let fits = |a: u64| owed.saturating_add(signed).saturating_add(a) <= *max_amount_minor;
                        // **Nothing its owner cannot supply**, counting what
                        // the pass already signed them to; the cooperative's
                        // order, nothing but what it holds for that order
                        // (`Economy::supply_order`).
                        let pass = supplying.get(owner).copied().unwrap_or(0);
                        let supplied = |a: u64| match &order {
                            Some(o) => self.economy.supply_order(o, a).short.is_none(),
                            None => self.economy.supply(*owner, pass + a, self.of_offer(&digest)).short.is_none(),
                        };
                        tx_amount_minor(st, &entry.tx)
                            .filter(|&a| entry.opener == Party::Member(*member) && bought && !in_default && fits(a))
                            .filter(|&a| supplied(a))
                            .map(|a| (*member, a))
                    }
                };
                let act = Act::Sign { digest: hex(&digest) };
                if let Some((member, a)) = accept {
                    if !out.iter().any(|(o, x): &(usize, Act)| *o == *owner && same_act(x, &act)) {
                        *drawn.entry((*owner, member)).or_insert(0) += a;
                        if order.is_none() {
                            *supplying.entry(*owner).or_insert(0) += a;
                        }
                        out.push((*owner, act));
                    }
                }
            }
        }
        out
    }

    // ------------------------------------------------- goods and hours --

    /// The seller, buyer and amount of a sale, where the transaction is one
    /// and the town has goods and hours to deliver it from
    /// (`EconomyConfig::stock`).
    fn sale_parties(&self, tx: &Tx) -> Option<(usize, usize, u64)> {
        let Tx::Sale { seller, buyer, amount, .. } = tx else { return None };
        if !self.economy.stocked() {
            return None;
        }
        Some((self.person_of_party(seller)?, self.person_of_party(buyer)?, State::to_minor(*amount)))
    }

    /// **Why `person` may not apply a sale its seller cannot supply whole
    /// now** (`Economy::supply`; the cooperative's sale of an `order`, out of
    /// what it holds for that order, `Economy::supply_order`): said to the
    /// seller with what it can supply, and to anybody else as a shopper learns
    /// it, that the seller cannot.
    fn short_of(&self, person: usize, tx: &Tx, of: Option<Of>, order: Option<&str>) -> Option<String> {
        let (seller, _, amount) = self.sale_parties(tx)?;
        let s = match order.filter(|_| Some(seller) == self.economy.anchor) {
            Some(o) => self.economy.supply_order(o, amount),
            None => self.economy.supply(seller, amount, of),
        };
        s.short?;
        Some(match seller == person {
            true => format!(
                "not signed: you can supply {} of this today and it is for {}",
                fmt_minor(s.amount),
                fmt_minor(amount)
            ),
            false => format!("not signed: {} cannot supply it today", self.name_of(seller)),
        })
    }

    /// **A signature that would complete a sale its seller cannot supply
    /// whole now is refused**, and the offer waits in the pool as before: a
    /// sale on edet completes whole or not at all. The cooperative's on an
    /// order is kept instead, until what it holds for the order covers it
    /// (`World::sign`, `ActResult::Kept`). Whether it would complete
    /// is the pool's own answer, asked of a copy of it.
    fn unsupplied(&self, person: usize, digest: &[u8; 32], req: &PendingSignReq) -> Option<String> {
        let d = hex(digest);
        let order = self.orders.contains_key(&d).then_some(d.as_str());
        let reason = self.short_of(person, &req.tx, self.of_offer(digest), order)?;
        let mut pool = self.pool.clone();
        let now = epochs(self.st().epoch);
        let scheme = Session { signer: req.signer };
        matches!(pool.sign(&scheme, self.st(), req.clone(), now), SignOutcome::Complete(_)).then_some(reason)
    }
}
