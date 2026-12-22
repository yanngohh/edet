//! What the service does on a poll: mirror, forward, refuse, and settle.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;

use edet_kernel::constants as k;
use edet_state::attest::set_fingerprint;
use edet_state::corridor::{
    entered_day_of, mirrors_page_path, path_safe, refusal_due, sends_page_path, unhandled, Quorum, SendRow,
    WireMirrorStatus,
};
use edet_state::errors::{Code, ET_COR_BUSY, ET_COR_NO_FORWARD, ET_COR_ROUTE, ET_COR_STALE_SET, ET_COR_UNFUNDED};
use edet_state::types::{CorridorStatus, Evidence, Key, MemberId, Party};
use edet_state::{State, Tx};

use crate::block::{hex32, SignedTx};
use crate::serve::pending::Ed25519;
use crate::serve::refusal::ET_ING_DUPLICATE;

use super::judge::{judge_mirrors_page, judge_page, judge_row, pages_of, runs_of, SendJudgement};
use super::read::fresh_nonce;
use super::service::{Duty, Ledger, Opened, Service, Spent, Topic, Verdict, Watch};
use super::{
    held, LineRead, CRANK_WINDOW_EPOCHS, KEEP_EPOCHS, MAX_FORWARDS_PER_POLL, MAX_OFFERS_PER_POLL,
    MAX_REFUSAL_PAGES_PER_POLL, MAX_SETTLE_PAGES_PER_POLL, SETTLE_CONCURRENCY, SHARED_PAGE_ROWS,
};

impl Service {
    /// **A forward the ledger refused, rested and said once**: built again
    /// no sooner than `forward_retry` after, until the send's wait is over and
    /// the page's refusal takes it. A route that cannot stand from here is
    /// refused at once by the next poll (`corridor::cannot_forward`); the
    /// other codes name what a vote or a payment here may mend.
    pub(super) fn forward_refused(&self, partner: &str, n: u64, code: Code, at: &str) {
        held(&self.retry).insert((partner.to_string(), n), Instant::now());
        let why = match code {
            ET_COR_NO_FORWARD => "this ledger holds no open corridor forwarding to the route's next chain",
            ET_COR_UNFUNDED => "the inbound row cannot fund it (its IOUs, its negative debt and its cover)",
            ET_COR_BUSY => "the inbound row's stale forwards on the onward corridor are at their cap",
            ET_COR_ROUTE => "its route cannot stand from here",
            ET_COR_STALE_SET => "the recorded partner set is past its trusting period",
            c if c.starts_with("ET-BND") => "the inbound row cannot pay its bond",
            _ => "",
        };
        self.report(
            Topic::Duty(Duty::Forward(partner.to_string(), n)),
            format!(
                "corridors: {partner}: send {n} is not forwarded: the ledger refused it {at}: {code} {why}; tried \
                 again every {:?} until its wait is over, then refused",
                self.forward_retry
            ),
        );
    }

    /// Submit `tx` unsigned for `duty` if `still` holds on the ledger as it
    /// stands now, and say a refusal at the ingress (a forward's is its
    /// caller's to say). The ledger is asked again here, under the lock,
    /// because the evidence took a round trip to read. `Ok(Some(hash))` for
    /// an envelope admitted, `Ok(None)` where the ledger no longer wants it.
    pub(super) async fn submit(
        &self,
        led: &Ledger,
        w: &Watch,
        duty: Duty,
        tx: Tx,
        still: impl FnOnce(&State) -> bool,
    ) -> Result<Option<[u8; 32]>, Code> {
        if !still(&self.node.lock().replica.state) {
            return Ok(None);
        }
        let stx = SignedTx {
            tx,
            nonce: fresh_nonce(),
            not_after_epoch: led.epoch + CRANK_WINDOW_EPOCHS,
            signers: Vec::new(),
            signatures: Vec::new(),
        };
        let hash = stx.hash().ok();
        let key = crate::mempool::crank_key(&stx.tx);
        let topic = Topic::Duty(duty.clone());
        match crate::serve::submit(&self.node, stx).await {
            Ok(()) => {
                // A forward built again after a refusal is not yet a forward
                // that stands: what was said of it stands until one commits.
                if !matches!(duty, Duty::Forward(..)) {
                    self.recovered(&topic);
                }
                if let Some(h) = hash {
                    held(&self.in_flight).insert(duty, h);
                }
                Ok(hash)
            }
            // **The queue holds this evidence under another envelope** (another
            // validator's copy gossiped in first): the duty is queued, so it
            // waits on that envelope as on its own, and says nothing.
            Err(ET_ING_DUPLICATE) if key.is_some() => {
                let holder = key.and_then(|k| self.node.lock().mempool.crank_holder(&k));
                if let Some(h) = holder {
                    held(&self.in_flight).insert(duty, h);
                }
                Ok(holder)
            }
            Err(code) => {
                if !matches!(duty, Duty::Forward(..)) {
                    self.report(topic, format!("corridors: {}: {duty:?}: refused at the ingress: {code}", w.partner));
                }
                Err(code)
            }
        }
    }

    // ------------------------------------------------ 1. mirror and forward --

    /// **The partner's line, read by the page and acted on by the number and
    /// by the page.** The numbers of the window the ledger has not handled, in
    /// runs (`runs_of`), each read as a page from its first number
    /// (`sends_page_path`), at most `MAX_PAGES_PER_POLL` pages a poll, the
    /// runs taken from a cursor that moves on past the last run started, so
    /// a run the partner answers slowly starves none of the others. Every row
    /// that is a number of the window is judged (`verdicts`): its refusal,
    /// where it is due, joins the page's (`refuse`); a send routed on is
    /// forwarded (`forward`); any other is offered to its beneficiary where
    /// no entry is held (`offer`). **The evidence a mirror or a forward carries
    /// is the page it was found on where the page is short
    /// (`SHARED_PAGE_ROWS`), and a page of its own otherwise**
    /// (`evidence_for`); a refusal carries the page.
    pub(super) async fn mirror(&self, led: &Ledger, w: &Watch, now_secs: u64) {
        if !path_safe(&led.chain_id) {
            self.report(
                Topic::Path(w.partner.clone()),
                format!(
                    "corridors: {}: this chain's id {:?} cannot stand in a URL path; no send can be read",
                    w.partner, led.chain_id
                ),
            );
            return;
        }
        let fp = set_fingerprint(&w.set);
        self.reconcile_entries(led, w, fp);
        let runs = runs_of(&w.unhandled);
        if runs.is_empty() {
            return;
        }
        // From the run after the one last started, round.
        let start = held(&self.line_cursor)
            .get(&w.partner)
            .map_or(0, |&last| runs.iter().position(|&(from, _)| from > last).unwrap_or(0));
        let mut spent = Spent::default();
        for i in 0..runs.len() {
            let (from, len) = runs[(start + i) % runs.len()];
            held(&self.line_cursor).insert(w.partner.clone(), from);
            self.read_run(led, w, fp, now_secs, from, from + len, &mut spent).await;
            if spent.exhausted() {
                return;
            }
        }
    }

    /// **What the service remembers of the entries it opened for the
    /// corridor, held against the pool as the ledger read it**
    /// (`Watch::entries`): one for a number the ledger handled, or opened at a
    /// rate or under a set no longer in force, is forgotten (the pool's went
    /// with the ledger read, to be offered again); one present and still
    /// holding a window the ledger takes is renewed; one gone is given
    /// `reopen_after` for a signed envelope to land (`queued`) and is then
    /// taken for declined: **not offered again**, the corridor refuses the
    /// number after its wait, or a beneficiary who said no is asked again
    /// every half minute.
    fn reconcile_entries(&self, led: &Ledger, w: &Watch, fp: [u8; 32]) {
        let mut opened = held(&self.opened);
        let mut declined = held(&self.declined);
        let keys: Vec<(String, u64)> = opened.keys().filter(|(p, _)| *p == w.partner).cloned().collect();
        for key in keys {
            let n = key.1;
            let Some(o) = opened.get_mut(&key) else { continue };
            if w.unhandled.binary_search(&n).is_err() || o.rate_ppb != w.rate_ppb || o.set != fp {
                opened.remove(&key);
                continue;
            }
            match w.entries.get(&n) {
                Some(&(digest, _, last)) if digest == o.digest && last >= led.epoch + KEEP_EPOCHS => {
                    o.vanished = None;
                }
                // Replaced, or too near the end of its window: offered again,
                // which replaces the number's entry.
                Some(_) => {
                    opened.remove(&key);
                }
                None => {
                    let since = *o.vanished.get_or_insert_with(Instant::now);
                    if !w.queued.contains(&n) && since.elapsed() >= self.reopen_after {
                        opened.remove(&key);
                        declined.insert((w.partner.clone(), n));
                    }
                }
            }
        }
    }

    /// Read the run `[from, end)` of the partner's line page by page and act
    /// on every number of the window on it, within the poll's budget. A page
    /// cut short goes on from its last row; the line ends where the partner's
    /// numbering does (`SendsPage::next_send`).
    #[allow(clippy::too_many_arguments)]
    async fn read_run(
        &self,
        led: &Ledger,
        w: &Watch,
        fp: [u8; 32],
        now_secs: u64,
        mut from: u64,
        end: u64,
        spent: &mut Spent,
    ) {
        while from < end && !spent.exhausted() {
            let path = sends_page_path(&led.chain_id, from, end - from);
            let topic = Topic::Page(w.partner.clone(), from);
            let Some(evidence) = self.evidence(w, &path, Quorum::Third, topic.clone(), true, None).await else {
                return;
            };
            spent.pages += 1;
            let page = match judge_page(&evidence.body, &w.partner, &led.chain_id, from) {
                Ok(page) => page,
                Err(why) => {
                    self.report(topic, format!("corridors: {}: {path}: refused: {why}", w.partner));
                    return;
                }
            };
            self.recovered(&topic);
            held(&self.line_reads)
                .insert(w.partner.clone(), LineRead { next_send: page.next_send, at: Instant::now() });
            let rows: Vec<&SendRow> = page
                .sends
                .iter()
                .filter(|row| w.unhandled.binary_search(&row.n).is_ok())
                .collect();
            let shared = page.sends.len() <= SHARED_PAGE_ROWS;
            self.act_on_page(led, w, (fp, now_secs), from, &rows, (&evidence, shared), spent)
                .await;
            // On past the page's last row, and past `from` whatever the rows
            // say: a page that names nothing ahead never reads twice.
            from = match page.sends.last() {
                Some(row) => row.n.saturating_add(1).max(from.saturating_add(1)),
                None => end,
            };
            if from >= page.next_send {
                return;
            }
        }
    }

    /// **What the ledger makes of the rows of a page that are numbers of the
    /// window not yet handled**, under one short lock: a refusal where the
    /// ledger's own rule says it is due (`corridor::refusal_due`), with why it
    /// does not wait where the wait is not what makes it due; else, by
    /// `judge_row`, a forward for a send routed on and an entry for any
    /// other.
    fn verdicts(&self, led: &Ledger, w: &Watch, rows: &[&SendRow]) -> Vec<Verdict> {
        let core = self.node.lock();
        let st = &core.replica.state;
        let Some(c) = st.corridors.get(&w.partner) else {
            return rows.iter().map(|_| Verdict::Wait).collect();
        };
        rows.iter()
            .map(|row| {
                let judged = judge_row(row, led.today, entered_day_of(&w.entered, row.n));
                match (refusal_due(st, &w.partner, c, row, led.today), judged) {
                    (Some(true), Ok(SendJudgement::Refuse)) => Verdict::Refuse(None),
                    (Some(true), Ok(SendJudgement::Mirror { .. })) => Verdict::Refuse(Some(
                        "cannot be mirrored here (its beneficiary cannot be paid, or a first payment is under the \
                         seat unit)"
                            .to_string(),
                    )),
                    (Some(true), Ok(SendJudgement::Forward { .. })) => Verdict::Refuse(Some(
                        "cannot be forwarded here (its beneficiary is no key, its amount floors to nothing at this \
                         corridor's rate, or its route cannot stand from here)"
                            .to_string(),
                    )),
                    (Some(true), Err(why)) => Verdict::Refuse(Some(format!("cannot be read ({why})"))),
                    (Some(false), Ok(SendJudgement::Mirror { beneficiary, amount_minor, .. })) => {
                        Verdict::Mirror { beneficiary, amount_minor }
                    }
                    (Some(false), Ok(SendJudgement::Forward { .. })) => Verdict::Forward,
                    // The ledger counts the wait from its own record of the
                    // window, which is the one that decides.
                    (Some(false), Ok(SendJudgement::Refuse)) => Verdict::Wait,
                    (_, Ok(SendJudgement::Stuck(why))) | (_, Err(why)) => Verdict::Stuck(why),
                    (None, Ok(_)) => Verdict::Stuck(format!("the partner reports send {} as settled", row.n)),
                }
            })
            .collect()
    }

    /// **Act on the rows of a page that are numbers of the window not yet
    /// handled**: every one whose refusal is due goes into ONE refusal
    /// carrying the page (`refuse`), said where it is refused before its wait
    /// is over; a send routed on is forwarded (`forward`) and any other is
    /// offered to its beneficiary (`offer`). A row held and inside its wait
    /// costs nothing: no read, no envelope.
    #[allow(clippy::too_many_arguments)]
    async fn act_on_page(
        &self,
        led: &Ledger,
        w: &Watch,
        (fp, now_secs): ([u8; 32], u64),
        from: u64,
        rows: &[&SendRow],
        (evidence, shared): (&Evidence, bool),
        spent: &mut Spent,
    ) {
        let verdicts = self.verdicts(led, w, rows);
        let shared = shared.then_some(evidence);
        let mut due = Vec::new();
        for (row, verdict) in rows.iter().zip(verdicts) {
            let n = row.n;
            let topic = Topic::Mirror(w.partner.clone(), n);
            match verdict {
                Verdict::Refuse(None) => due.push(n),
                Verdict::Refuse(Some(why)) => {
                    self.report(topic, format!("corridors: {}: send {n} {why}; refusing it at once", w.partner));
                    due.push(n);
                }
                Verdict::Stuck(why) => {
                    self.report(topic, format!("corridors: {}: send {n}: nothing can be done: {why}", w.partner));
                }
                Verdict::Wait => {}
                Verdict::Mirror { beneficiary, amount_minor } => {
                    self.offer(led, w, (fp, now_secs), n, (beneficiary, amount_minor), shared, spent)
                        .await;
                }
                Verdict::Forward => self.forward(led, w, n, shared, spent).await,
            }
        }
        if !due.is_empty() {
            self.refuse(led, w, from, due, evidence, spent).await;
        }
    }

    /// **Offer the partner's send `n` to its beneficiary**: the entry, unless
    /// the number is held already (an entry in the pool, a mirror waiting for
    /// a block, one the beneficiary declined, or one gone and not yet taken
    /// for declined), at most `MAX_OFFERS_PER_POLL` a poll.
    #[allow(clippy::too_many_arguments)]
    async fn offer(
        &self,
        led: &Ledger,
        w: &Watch,
        (fp, now_secs): ([u8; 32], u64),
        n: u64,
        paid: (Key, u64),
        shared: Option<&Evidence>,
        spent: &mut Spent,
    ) {
        let key = (w.partner.clone(), n);
        let held_already = w.entries.contains_key(&n)
            || w.queued.contains(&n)
            || held(&self.declined).contains(&key)
            || held(&self.opened).contains_key(&key);
        if held_already || spent.offers >= MAX_OFFERS_PER_POLL {
            return;
        }
        let topic = Topic::Mirror(w.partner.clone(), n);
        let Some(evidence) = self.evidence_for(led, w, n, shared, &topic).await else { return };
        spent.offers += 1;
        self.open_entry(led, w, n, evidence, paid, fp, now_secs);
    }

    /// **Forward the partner's send `n`** on toward its route's next chain:
    /// the unsigned `CorridorForward`, one in flight a number, at most
    /// `MAX_FORWARDS_PER_POLL` a poll, none for a number the ledger refused a
    /// forward of less than `forward_retry` ago (`forward_refused`). The
    /// ledger takes it where the route's next chain is a corridor of this
    /// ledger with its forwarding dial on and the inbound row can fund and
    /// bond it; it never becomes a mirror entry.
    async fn forward(&self, led: &Ledger, w: &Watch, n: u64, shared: Option<&Evidence>, spent: &mut Spent) {
        let duty = Duty::Forward(w.partner.clone(), n);
        if self.waiting(&duty, &w.partner) {
            return;
        }
        let resting = held(&self.retry)
            .get(&(w.partner.clone(), n))
            .is_some_and(|at| at.elapsed() < self.forward_retry);
        if resting || spent.forwards >= MAX_FORWARDS_PER_POLL {
            return;
        }
        let topic = Topic::Mirror(w.partner.clone(), n);
        let Some(evidence) = self.evidence_for(led, w, n, shared, &topic).await else { return };
        spent.forwards += 1;
        let partner = w.partner.clone();
        let tx = Tx::CorridorForward { partner: partner.clone(), n, evidence };
        let submitted = self
            .submit(led, w, duty, tx, move |st| {
                st.corridors
                    .get(&partner)
                    .is_some_and(|c| c.status == CorridorStatus::Open && unhandled(c, n))
            })
            .await;
        if let Err(code) = submitted {
            self.forward_refused(&w.partner, n, code, "at the ingress");
        }
    }

    /// **The evidence number `n` carries**: the page it was found on where
    /// that is short enough to share (`SHARED_PAGE_ROWS`), else a page of its
    /// own, read now and held to name the number still.
    async fn evidence_for(
        &self,
        led: &Ledger,
        w: &Watch,
        n: u64,
        shared: Option<&Evidence>,
        topic: &Topic,
    ) -> Option<Evidence> {
        if let Some(evidence) = shared {
            return Some(evidence.clone());
        }
        let path = sends_page_path(&led.chain_id, n, 1);
        let evidence = self.evidence(w, &path, Quorum::Third, topic.clone(), true, None).await?;
        match judge_page(&evidence.body, &w.partner, &led.chain_id, n) {
            Ok(page) if page.sends.iter().any(|row| row.n == n) => Some(evidence),
            Ok(_) => {
                self.report(
                    topic.clone(),
                    format!("corridors: {}: {path}: the page no longer carries send {n}", w.partner),
                );
                None
            }
            Err(why) => {
                self.report(topic.clone(), format!("corridors: {}: {path}: refused: {why}", w.partner));
                None
            }
        }
    }

    /// **Refuse the page's due numbers in one envelope**: the unsigned
    /// `CorridorRefuse` carrying the page read from `from`, which refuses
    /// every number of the window on it whose refusal is due, at most
    /// `MAX_REFUSAL_PAGES_PER_POLL` a poll, none while one for the page is in
    /// flight, and none for numbers another refusal in flight carries already
    /// (`refusing`).
    async fn refuse(
        &self,
        led: &Ledger,
        w: &Watch,
        from: u64,
        mut due: Vec<u64>,
        evidence: &Evidence,
        spent: &mut Spent,
    ) {
        let duty = Duty::Refuse(w.partner.clone(), from);
        if self.waiting(&duty, &w.partner) {
            return;
        }
        let carried: Vec<(u64, [u8; 32])> = {
            let refusing = held(&self.refusing);
            due.iter()
                .filter_map(|&n| refusing.get(&(w.partner.clone(), n)).map(|&h| (n, h)))
                .collect()
        };
        if !carried.is_empty() {
            let landing: BTreeSet<u64> = {
                let core = self.node.lock();
                carried
                    .iter()
                    .filter(|(_, hash)| core.tx_pending(hash))
                    .map(|&(n, _)| n)
                    .collect()
            };
            due.retain(|n| !landing.contains(n));
        }
        if due.is_empty() || spent.refusals >= MAX_REFUSAL_PAGES_PER_POLL {
            return;
        }
        spent.refusals += 1;
        let (partner, numbers) = (w.partner.clone(), due.clone());
        let tx = Tx::CorridorRefuse { partner: partner.clone(), evidence: evidence.clone() };
        let submitted = self
            .submit(led, w, duty, tx, move |st| {
                st.corridors
                    .get(&partner)
                    .is_some_and(|c| c.status == CorridorStatus::Open && numbers.iter().any(|&n| unhandled(c, n)))
            })
            .await;
        if let Ok(Some(hash)) = submitted {
            let mut refusing = held(&self.refusing);
            for n in due {
                refusing.insert((w.partner.clone(), n), hash);
            }
        }
    }

    /// Open the pending entry for the partner's send `n`, for the beneficiary
    /// to sign: addressed to the member that holds the key, or to the key
    /// itself where it has no row here (the mirror seats it on the corridor
    /// row's reach). The entry carries the partner's amount and the mirror the
    /// rate in force, at which the inbox prices it (`amount_paid_minor`,
    /// `rate_ppb`). No signature is verified here: the pool is asked for a
    /// digest.
    #[allow(clippy::too_many_arguments)]
    fn open_entry(
        &self,
        led: &Ledger,
        w: &Watch,
        n: u64,
        evidence: Evidence,
        (beneficiary, amount_minor): (Key, u64),
        fp: [u8; 32],
        now_secs: u64,
    ) {
        let nonce = fresh_nonce();
        let not_after_epoch = led.epoch + k::MAX_TX_LIFETIME_EPOCHS;
        let mut guard = self.node.lock();
        let core = &mut *guard;
        let st = &core.replica.state;
        let Some(c) = st.corridors.get(&w.partner) else { return };
        if c.status != CorridorStatus::Open || !unhandled(c, n) {
            return;
        }
        let seller: Party = match st.member_of_key(&beneficiary) {
            Some(id) => Party::Member(id),
            None => Party::Key(beneficiary),
        };
        let (row, rate_ppb): (MemberId, u64) = (c.row, c.rate_ppb);
        // **The rate in force, signed**: the ledger refuses the mirror at any
        // other (`ET-COR-014`), so a rate vote enacted before the block cannot
        // change the figure the beneficiary consented to.
        let tx =
            Tx::CorridorMirror { partner: w.partner.clone(), n, evidence, seller, maturity_epochs: led.term, rate_ppb };
        let topic = Topic::Mirror(w.partner.clone(), n);
        let opened = core.reads.pending().open_corridor(
            &Ed25519,
            st,
            row,
            &w.partner,
            n,
            amount_minor,
            tx,
            nonce,
            not_after_epoch,
            seller,
            now_secs,
        );
        match opened {
            Ok(digest) => {
                drop(guard);
                held(&self.opened).insert((w.partner.clone(), n), Opened { digest, set: fp, rate_ppb, vanished: None });
                self.recovered(&topic);
                (self.say)(&format!(
                    "corridors: {}: send {n} awaits {}'s signature to be mirrored",
                    w.partner,
                    hex32(&beneficiary)
                ));
            }
            Err(why) => {
                drop(guard);
                self.report(
                    topic,
                    format!("corridors: {}: send {n}: the pending pool did not take the mirror: {why}", w.partner),
                );
            }
        }
    }

    // ----------------------------------------------------------- 2. settle --

    /// **Our sends in flight, by the page of the partner's record of them**
    /// (`mirrors_page_path`, `corridor::MirrorsPage`): the numbers in flight
    /// in runs (`runs_of`, cut at the window), each run read from its first
    /// number, at most `MAX_SETTLE_PAGES_PER_POLL` pages a poll and
    /// `SETTLE_CONCURRENCY` runs at once, the runs taken from a cursor that
    /// moves on past the last run started, so a run the partner does not
    /// answer for starves none of the others. A page naming one of them
    /// mirrored or refused is ONE settlement of every one it names
    /// (`settle_run`).
    pub(super) async fn settle(self: &Arc<Self>, led: &Arc<Ledger>, w: &Arc<Watch>) {
        if w.in_flight.is_empty() || !path_safe(&led.chain_id) {
            return;
        }
        let runs = pages_of(&w.in_flight);
        let picks: Vec<(u64, u64)> = {
            let mut cursor = held(&self.cursor);
            let start = cursor
                .get(&w.partner)
                .map_or(0, |&last| runs.iter().position(|&(from, _)| from > last).unwrap_or(0));
            let picks: Vec<(u64, u64)> = runs
                .iter()
                .cycle()
                .skip(start)
                .take(MAX_SETTLE_PAGES_PER_POLL.min(runs.len()))
                .copied()
                .collect();
            if let Some(&(last, _)) = picks.last() {
                cursor.insert(w.partner.clone(), last);
            }
            picks
        };
        let budget = Arc::new(std::sync::atomic::AtomicUsize::new(MAX_SETTLE_PAGES_PER_POLL));
        let room = Arc::new(tokio::sync::Semaphore::new(SETTLE_CONCURRENCY));
        let mut tasks = tokio::task::JoinSet::new();
        for (from, len) in picks {
            let (service, led, w, room, budget) = (self.clone(), led.clone(), w.clone(), room.clone(), budget.clone());
            tasks.spawn(async move {
                let _place = room.acquire().await;
                service.settle_run(&led, &w, from, from + len, &budget).await;
            });
        }
        while let Some(done) = tasks.join_next().await {
            if let Err(e) = done {
                (self.say)(&format!("corridors: a settlement task failed: {e}"));
            }
        }
    }

    /// Read the partner's record of our run `[from, end)` page by page, while
    /// the poll's `budget` of pages lasts, and settle by every page that names
    /// a send of ours in flight mirrored or refused, one envelope a page,
    /// none while one for the page is in flight. A page cut short goes on
    /// from its last row.
    async fn settle_run(
        &self,
        led: &Ledger,
        w: &Watch,
        mut from: u64,
        end: u64,
        budget: &std::sync::atomic::AtomicUsize,
    ) {
        use std::sync::atomic::Ordering;
        while from < end {
            let duty = Duty::Settle(w.partner.clone(), from);
            if self.waiting(&duty, &w.partner) {
                return;
            }
            if budget
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| left.checked_sub(1))
                .is_err()
            {
                return;
            }
            let limit = (end - from).min(k::CORRIDOR_WINDOW);
            let path = mirrors_page_path(&led.chain_id, from, limit);
            let topic = Topic::Settle(w.partner.clone(), from);
            let Some(evidence) = self.evidence(w, &path, Quorum::Third, topic.clone(), true, None).await else {
                return;
            };
            let page = match judge_mirrors_page(&evidence.body, &w.partner, &led.chain_id, from) {
                Ok(page) => page,
                Err(why) => {
                    self.report(topic, format!("corridors: {}: {path}: refused: {why}", w.partner));
                    return;
                }
            };
            let settled: Vec<u64> = page
                .rows
                .iter()
                .filter(|r| r.n >= from && r.n - from < limit && r.status != WireMirrorStatus::Pending)
                .filter(|r| w.in_flight.binary_search(&r.n).is_ok())
                .map(|r| r.n)
                .collect();
            let last = page.rows.last().map(|r| r.n);
            if !settled.is_empty() {
                let partner = w.partner.clone();
                let tx = Tx::CorridorSettle { partner: partner.clone(), evidence };
                let _ = self
                    .submit(led, w, duty, tx, move |st| {
                        st.corridors
                            .get(&partner)
                            .is_some_and(|c| settled.iter().any(|n| c.in_flight.contains_key(n)))
                    })
                    .await;
            }
            from = match last {
                Some(n) => n.saturating_add(1).max(from.saturating_add(1)),
                None => return,
            };
        }
    }
}
