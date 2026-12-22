//! The service itself: what it watches, what it has spent this poll, the ledger it
//! reads, and the loop that polls each open corridor.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use edet_kernel::constants as k;
use edet_state::corridor::{trust_lapsed, unhandled_numbers, Quorum};
use edet_state::errors::ET_COR_STALE_SET;
use edet_state::types::{CorridorStatus, Evidence, Key};
use edet_state::Tx;

use crate::block::hex32;
use crate::serve::Node;

use super::judge::any_on_page;
use super::read::{ask, assemble, fresh_nonce, hex, set_aside_stale, wall_secs, Asked, ReadCredential};
use super::route::{DeepRouteCache, RouteCache};
use super::{
    held, CorridorsConfig, LineRead, Sink, DEEP_READ_TIMEOUT, FORWARD_RETRY, MAX_FORWARDS_PER_POLL,
    MAX_OFFERS_PER_POLL, MAX_PAGES_PER_POLL, MAX_REFUSAL_PAGES_PER_POLL, READ_TIMEOUT, RELOG_AFTER, REOPEN_AFTER,
    RESTART_FIRST, RESTART_MAX,
};

// ---------------------------------------------------------------- the task --

/// What one poll reads of the ledger for a corridor, taken under a short lock
/// and used with none held.
pub(super) struct Watch {
    pub(super) partner: String,
    pub(super) urls: Vec<String>,
    pub(super) set: Vec<(Key, u64)>,
    pub(super) partner_height: u64,
    /// The epoch the recorded set was recorded or last read again
    /// (`Corridor.recorded_epoch`): its trusting period counts from it.
    pub(super) recorded_epoch: u64,
    /// The rate a mirror pays at, the partner's unit as recorded and the
    /// partner height it was read at (`Corridor.rate_ppb`, `partner_unit`,
    /// `unit_height`).
    pub(super) rate_ppb: u64,
    pub(super) partner_unit: u64,
    pub(super) unit_height: u64,
    /// **The numbers of the window the ledger has not handled**, in order
    /// (`corridor::unhandled_numbers`): the partner's line as the ledger sees
    /// it, what the poll reads by the page.
    pub(super) unhandled: Vec<u64>,
    /// The days the window's numbers entered it (`Corridor.entered`): the
    /// refusal's wait counts from the later of a number's and its send's day.
    pub(super) entered: Vec<(u64, u64)>,
    /// **Our sends in flight**, in number order (`Corridor.in_flight`): what
    /// the settle duty reads the partner's record of, by the page, from a
    /// cursor (`MAX_SETTLE_PAGES_PER_POLL`).
    pub(super) in_flight: Vec<u64>,
    /// The pending entries the node holds for this corridor, by the number
    /// each mirrors: the digest, the rate the mirror carries and the last
    /// epoch of its window.
    pub(super) entries: BTreeMap<u64, ([u8; 32], u64, u64)>,
    /// The numbers whose mirror is waiting in the mempool for a block.
    pub(super) queued: BTreeSet<u64>,
}

/// What one poll has spent of its budget on one corridor's line.
#[derive(Default)]
pub(super) struct Spent {
    pub(super) pages: usize,
    pub(super) offers: usize,
    pub(super) forwards: usize,
    /// Refusals submitted, each a page.
    pub(super) refusals: usize,
}

impl Spent {
    /// Whether nothing more can be read or done this poll.
    pub(super) fn exhausted(&self) -> bool {
        self.pages >= MAX_PAGES_PER_POLL
            || (self.offers >= MAX_OFFERS_PER_POLL
                && self.forwards >= MAX_FORWARDS_PER_POLL
                && self.refusals >= MAX_REFUSAL_PAGES_PER_POLL)
    }
}

pub(super) struct Ledger {
    pub(super) chain_id: String,
    pub(super) epoch: u64,
    /// The calendar day (`State::calendar_epoch`).
    pub(super) today: u64,
    /// The term a mirror is booked at.
    pub(super) term: u64,
    watches: Vec<Arc<Watch>>,
}

/// A duty with an envelope in flight, so no second one is built.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Duty {
    /// A page of the partner's line refused, by the number it starts at.
    Refuse(String, u64),
    /// A page of the partner's record of our line settled by, by the number
    /// it starts at.
    Settle(String, u64),
    /// One of the partner's sends forwarded, by its number.
    Forward(String, u64),
    /// The partner's set followed to a changed one.
    SetUpdate(String),
    /// The partner's set read again unchanged, so the record is renewed.
    Confirm(String),
    UnitUpdate(String),
}

/// What a thing the service remembers is about, so it is forgotten once the
/// ledger is past it.
enum About<'a> {
    /// One number of the partner's line: past once it is handled.
    Line(&'a str, u64),
    /// A page of the partner's line from a number: past once no number a
    /// page from there could name is unhandled.
    LinePage(&'a str, u64),
    /// A page of the partner's record of our line from a number: past once
    /// no number a page from there could name is in flight.
    OursPage(&'a str, u64),
}

impl Duty {
    fn about(&self) -> Option<About<'_>> {
        match self {
            Duty::Refuse(p, from) => Some(About::LinePage(p, *from)),
            Duty::Settle(p, from) => Some(About::OursPage(p, *from)),
            Duty::Forward(p, n) => Some(About::Line(p, *n)),
            Duty::SetUpdate(_) | Duty::Confirm(_) | Duty::UnitUpdate(_) => None,
        }
    }
}

/// What the service has said about, so it says each once and forgets it when
/// the ledger is past it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Topic {
    /// One of the partner's sends in the window, by its number: its mirror
    /// or its forward.
    Mirror(String, u64),
    /// A page of the partner's line, by the number it starts at.
    Page(String, u64),
    /// A page of the partner's record of our sends, by the number it starts
    /// at.
    Settle(String, u64),
    /// An envelope in flight for a duty.
    Duty(Duty),
    /// The partner's set.
    Set(String),
    /// The recorded set, past its trusting period.
    Trust(String),
    /// The partner's unit.
    Unit(String),
    /// The partner's side of its corridor to us.
    Rate(String),
    /// A route search's read of a partner.
    Route(String),
    /// A read of the partner this node cannot sign.
    Reader(String),
    /// A path this chain's id cannot stand in.
    Path(String),
}

impl Topic {
    fn about(&self) -> Option<About<'_>> {
        match self {
            Topic::Mirror(p, n) | Topic::Page(p, n) => Some(About::Line(p, *n)),
            Topic::Settle(p, from) => Some(About::OursPage(p, *from)),
            Topic::Duty(duty) => duty.about(),
            Topic::Set(_)
            | Topic::Trust(_)
            | Topic::Unit(_)
            | Topic::Rate(_)
            | Topic::Route(_)
            | Topic::Reader(_)
            | Topic::Path(_) => None,
        }
    }
}

/// The entry the service opened for a number of a corridor, as it remembers
/// it (`Service::opened`, by partner and number).
#[derive(Clone, Debug)]
pub(super) struct Opened {
    pub(super) digest: [u8; 32],
    /// The fingerprint of the recorded set the evidence was checked against.
    pub(super) set: [u8; 32],
    /// The corridor's rate in force when it was opened, which the mirror
    /// carries and the ledger holds it to (`ET-COR-014`).
    pub(super) rate_ppb: u64,
    /// When the entry was found gone (signed, and so on its way to a block, or
    /// declined), if it was.
    pub(super) vanished: Option<Instant>,
}

/// What the ledger makes of one row of a page of the partner's line, judged
/// under one short lock for the page (`Service::verdicts`).
pub(super) enum Verdict {
    /// Its refusal is due: on the page's refusal, with why it does not wait
    /// where it is refused before its wait is over.
    Refuse(Option<String>),
    /// An entry for the beneficiary to sign.
    Mirror { beneficiary: Key, amount_minor: u64 },
    /// A forward on toward its route's next chain.
    Forward,
    /// Nothing to do now.
    Wait,
    /// Nothing can be done, named.
    Stuck(String),
}

/// The validators said to be set aside as stale, by partner and path: the
/// recorded height they were measured against and the keys said at it.
type StaleSaid = BTreeMap<(String, String), (u64, BTreeSet<Key>)>;

/// The corridor service of one node.
pub struct Service {
    pub(super) node: Arc<Node>,
    pub(super) cfg: CorridorsConfig,
    pub(super) say: Sink,
    /// **The service's own client**: it follows no redirect, since a partner
    /// that answers a read with a `3xx` is answering for another address than
    /// the operator named (a fault), and gives up after `READ_TIMEOUT`.
    pub(super) client: reqwest::Client,
    /// The same client with `DEEP_READ_TIMEOUT`, for a partner's route search.
    pub(super) deep_client: reqwest::Client,
    pub(super) in_flight: Mutex<BTreeMap<Duty, [u8; 32]>>,
    /// The partner's numbers a refusal in flight carries, by partner and
    /// number: the envelope's hash, so a page read again from another number
    /// does not refuse them a second time while the first lands.
    pub(super) refusing: Mutex<BTreeMap<(String, u64), [u8; 32]>>,
    pub(super) opened: Mutex<BTreeMap<(String, u64), Opened>>,
    pub(super) said: Mutex<BTreeMap<Topic, (String, Instant)>>,
    /// The numbers whose entry a beneficiary declined (or that never landed),
    /// by partner: not offered again, the corridor refuses them after the wait.
    pub(super) declined: Mutex<BTreeSet<(String, u64)>>,
    /// The forwards the ledger refused for a reason that may mend, by partner
    /// and number: when, so the next is built no sooner than `FORWARD_RETRY`
    /// after.
    pub(super) retry: Mutex<BTreeMap<(String, u64), Instant>>,
    /// Absent-with-faults answers already said, once per number.
    pub(super) absent: Mutex<BTreeSet<Topic>>,
    /// The validators said to be set aside as stale (`set_aside_stale`), by
    /// partner and path: the recorded height they were measured against and
    /// the keys said at it, so each is said once a height.
    pub(super) stale: Mutex<StaleSaid>,
    /// The first number of the last run of a corridor's sends in flight read,
    /// so the next poll begins with the run after it.
    pub(super) cursor: Mutex<BTreeMap<String, u64>>,
    /// The first number of the last run of a corridor's line read, so the
    /// next poll begins with the run after it (`runs_of`).
    pub(super) line_cursor: Mutex<BTreeMap<String, u64>>,
    /// **The partner's line as last read** (`read_run`), by partner: what
    /// the metrics page says of how far behind the duties run
    /// (`line_reads`).
    pub(super) line_reads: Mutex<BTreeMap<String, LineRead>>,
    /// A route search's answers (`route_to`), kept `ROUTE_CACHE_SECS`.
    pub(super) routes: Mutex<RouteCache>,
    /// A deeper route search's answers (`deep_route`), kept `ROUTE_CACHE_SECS`.
    pub(super) deep_routes: Mutex<DeepRouteCache>,
    /// How long an entry stays gone before it is taken for declined.
    pub(super) reopen_after: Duration,
    /// How long a forward the ledger refused for a mendable reason rests.
    pub(super) forward_retry: Duration,
    /// How long a corridor's loop rests after a panic, first and at most
    /// (`RESTART_FIRST`, `RESTART_MAX`).
    restart: (Duration, Duration),
    /// Panics a test injects into the next polls, and the polls that ran.
    #[cfg(test)]
    injected: InjectedPanics,
}

/// A test's panics in a corridor's duties: how many of the next polls panic,
/// and how many polls ran past that point.
#[cfg(test)]
#[derive(Default)]
struct InjectedPanics {
    pub(super) left: std::sync::atomic::AtomicUsize,
    pub(super) polls: std::sync::atomic::AtomicUsize,
}

impl Service {
    pub fn new(node: Arc<Node>, cfg: CorridorsConfig, say: Sink) -> Service {
        // **The bounds or no service**: a client that failed to build (only
        // TLS initialisation can, at start) stops the node here, by name. The
        // default client would follow redirects and wait for ever, which the
        // service's every read is written against.
        let client_for = |timeout: Duration| {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(timeout)
                .connect_timeout(READ_TIMEOUT)
                .build()
                .expect("corridors: the service's HTTP client did not build (TLS initialisation)")
        };
        Service {
            node,
            cfg,
            say,
            client: client_for(READ_TIMEOUT),
            deep_client: client_for(DEEP_READ_TIMEOUT),
            in_flight: Default::default(),
            refusing: Default::default(),
            opened: Default::default(),
            said: Default::default(),
            declined: Default::default(),
            retry: Default::default(),
            absent: Default::default(),
            stale: Default::default(),
            cursor: Default::default(),
            line_cursor: Default::default(),
            line_reads: Default::default(),
            routes: Default::default(),
            deep_routes: Default::default(),
            reopen_after: REOPEN_AFTER,
            forward_retry: FORWARD_RETRY,
            restart: (RESTART_FIRST, RESTART_MAX),
            #[cfg(test)]
            injected: Default::default(),
        }
    }

    /// **This service answers the node's route searches** (`route_on`,
    /// `/corridor/route`): the node holds it weakly, since it holds the node.
    pub fn serve_routes(self: &Arc<Self>) {
        let _ = self.node.corridor_service.set(Arc::downgrade(self));
    }

    /// The same service taking a vanished entry for declined after `after`,
    /// where a test cannot wait the half minute.
    #[cfg(test)]
    pub(crate) fn reopening_after(mut self, after: Duration) -> Service {
        self.reopen_after = after;
        self
    }

    /// The same service resting a forward the ledger refused for `after`,
    /// where a test cannot wait the minute.
    #[cfg(test)]
    pub(crate) fn retrying_forwards_after(mut self, after: Duration) -> Service {
        self.forward_retry = after;
        self
    }

    /// Every forward at rest has rested its `forward_retry` out: what the wait
    /// would do, done to the record, so a test of what follows the rest waits
    /// for nothing and depends on no machine's pace.
    #[cfg(test)]
    pub(crate) fn forward_rests_are_over(&self) {
        for at in held(&self.retry).values_mut() {
            *at = at
                .checked_sub(self.forward_retry)
                .expect("a rest short enough to count back from now");
        }
    }

    /// The same service resting a corridor's loop from `first` to `max` after
    /// a panic, where a test cannot wait the seconds.
    #[cfg(test)]
    pub(crate) fn restarting_after(mut self, first: Duration, max: Duration) -> Service {
        self.restart = (first, max);
        self
    }

    /// The same service panicking in its next `n` polls, as a duty that met
    /// what it was not written for would.
    #[cfg(test)]
    pub(crate) fn panicking(self, n: usize) -> Service {
        self.injected.left.store(n, std::sync::atomic::Ordering::SeqCst);
        self
    }

    /// The polls that ran past the injected panics.
    #[cfg(test)]
    pub(crate) fn polls(&self) -> usize {
        self.injected.polls.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The partner lines this service has read, by partner (`LineRead`).
    pub fn line_reads(&self) -> BTreeMap<String, LineRead> {
        held(&self.line_reads).clone()
    }

    /// How many things the service remembers about numbers: the envelopes in
    /// flight, what it has said, the declined and the absent.
    #[cfg(test)]
    pub(crate) fn remembered(&self) -> usize {
        held(&self.in_flight).len() + held(&self.said).len() + held(&self.declined).len() + held(&self.absent).len()
    }

    /// **Each corridor runs in a loop of its own**, on its own interval: a
    /// partner that answers slowly or not at all holds up its own duties and
    /// no other corridor's; one whose duties panic is started again
    /// (`keep_running`).
    pub(crate) async fn run(self: Arc<Self>) {
        let every = Duration::from_secs(self.cfg.poll_secs.max(1));
        (self.say)(&format!("corridors: watching {} partner(s), every {}s", self.cfg.partners.len(), every.as_secs()));
        let mut loops = tokio::task::JoinSet::new();
        for partner in self.cfg.partners.keys() {
            let (service, partner) = (self.clone(), partner.clone());
            loops.spawn(async move { service.keep_running(partner, every).await });
        }
        while let Some(done) = loops.join_next().await {
            if let Err(e) = done {
                (self.say)(&format!("corridors: a corridor's loop ended: {e}"));
            }
        }
    }

    /// **A corridor's loop outlives a panic in its duties**: the loop runs as
    /// a task of its own, and a panic that ends it is said in one line and
    /// the loop started again after a rest (`RESTART_FIRST`, doubled up to
    /// `RESTART_MAX`). What a duty had in flight is the service's state, kept
    /// across the restart; the node's lock is taken poisoned or not.
    async fn keep_running(self: Arc<Self>, partner: String, every: Duration) {
        let (first, max) = self.restart;
        let mut rest = first;
        loop {
            let (service, name) = (self.clone(), partner.clone());
            let started = Instant::now();
            let ended = tokio::spawn(async move {
                let mut tick = tokio::time::interval(every);
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    tick.tick().await;
                    service.poll_one(name.clone()).await;
                }
            })
            .await;
            // The loop never returns, so its task ends only by a panic or a
            // cancellation.
            let Err(e) = ended;
            if !e.is_panic() {
                (self.say)(&format!("corridors: {partner}: the corridor's loop ended: {e}"));
                return;
            }
            if started.elapsed() >= max {
                rest = first;
            }
            let payload = e.into_panic();
            let why = payload
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "a panic with no message".to_string());
            (self.say)(&format!(
                "corridors: {partner}: the corridor's duties panicked ({why}); its loop starts again in {}s",
                rest.as_secs_f64()
            ));
            tokio::time::sleep(rest).await;
            rest = rest.saturating_mul(2).min(max);
        }
    }

    /// One poll of every corridor this node is configured for, each in its own
    /// task, all joined. The loops of `run` poll one corridor each; this is
    /// all of them once, for a caller that drives the service by hand.
    pub async fn poll(self: &Arc<Self>) {
        let mut tasks = tokio::task::JoinSet::new();
        for partner in self.cfg.partners.keys().cloned() {
            let service = self.clone();
            tasks.spawn(async move { service.poll_one(partner).await });
        }
        while let Some(done) = tasks.join_next().await {
            if let Err(e) = done {
                (self.say)(&format!("corridors: a duty task failed: {e}"));
            }
        }
    }

    /// One poll of the corridor to `partner`: the line (mirror, forward,
    /// refuse), settle, set, unit, rate.
    async fn poll_one(self: &Arc<Self>, partner: String) {
        #[cfg(test)]
        {
            use std::sync::atomic::Ordering::SeqCst;
            if self.injected.left.try_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_ok() {
                panic!("an injected panic in the duties of {partner}");
            }
            self.injected.polls.fetch_add(1, SeqCst);
        }
        let now_secs = self.node.propose_time();
        let ledger = Arc::new(self.read_ledger(&partner));
        for w in &ledger.watches {
            self.forget_past(w);
            // **A record past its trusting period counts nothing the partner
            // attests** (`ET-COR-017`): no mirror is offered, no refusal,
            // settlement or unit update built, and the one duty that mends it
            // runs, the set read again.
            if self.lapsed(&ledger, w) {
                self.set(&ledger, w).await;
                self.rate(&ledger, w).await;
                continue;
            }
            self.mirror(&ledger, w, now_secs).await;
            self.settle(&ledger, w).await;
            self.set(&ledger, w).await;
            self.unit(&ledger, w).await;
            self.rate(&ledger, w).await;
        }
    }

    /// **Whether the recorded set has outlived its trusting period**
    /// (`corridor::trust_lapsed`), said once while it stays so, with how a
    /// record is renewed: the ledger refuses every mirror, forward, refusal,
    /// settlement and unit update on it until the set is read again.
    fn lapsed(&self, led: &Ledger, w: &Watch) -> bool {
        let topic = Topic::Trust(w.partner.clone());
        if !trust_lapsed(led.epoch, w.recorded_epoch) {
            self.recovered(&topic);
            return false;
        }
        self.report(
            topic,
            format!(
                "corridors: {}: the recorded partner set was recorded at epoch {}, more than {} epochs before the \
                 ledger's {}, and nothing it attests counts ({ET_COR_STALE_SET}) until the set is read again by a \
                 set update that more than two thirds of the recorded validators attest; a partner that cannot \
                 attest it is followed by a repointing at two thirds of the seed",
                w.partner,
                w.recorded_epoch,
                k::CORRIDOR_TRUST_EPOCHS,
                led.epoch
            ),
        );
        true
    }

    /// The ledger as the duties read it, and the housekeeping that follows
    /// from it: an entry the ledger has moved past is dropped.
    fn read_ledger(&self, only: &str) -> Ledger {
        let mut guard = self.node.lock();
        let core = &mut *guard;
        let st = &core.replica.state;
        let mut watches = Vec::new();
        for (partner, urls) in self.cfg.partners.iter().filter(|(p, _)| p.as_str() == only) {
            let open = st.corridors.get(partner).filter(|c| c.status == CorridorStatus::Open);
            let Some(c) = open else {
                core.pending().drop_corridor(partner);
                continue;
            };
            let unhandled = unhandled_numbers(c);
            // The entries the node holds, each with the rate its mirror
            // carries: one for a number the ledger handled can no longer
            // apply, and one at a rate the ledger no longer has is refused at
            // apply (`ET-COR-014`); both are dropped, the latter to be
            // offered again at the rate in force.
            let mut entries: BTreeMap<u64, ([u8; 32], u64, u64)> = core
                .pending()
                .corridor_entries(partner)
                .into_iter()
                .map(|(n, (digest, e))| {
                    let rate = match &e.tx {
                        Tx::CorridorMirror { rate_ppb, .. } => *rate_ppb,
                        _ => c.rate_ppb,
                    };
                    (n, (digest, rate, e.not_after_epoch))
                })
                .collect();
            let stale: Vec<u64> = entries
                .iter()
                .filter(|(n, (_, rate, _))| unhandled.binary_search(n).is_err() || *rate != c.rate_ppb)
                .map(|(&n, _)| n)
                .collect();
            for n in &stale {
                entries.remove(n);
            }
            let queued: BTreeSet<u64> = core
                .mempool
                .iter()
                .filter_map(|(stx, _)| match &stx.tx {
                    Tx::CorridorMirror { partner: p, n, .. } if p == partner => Some(*n),
                    _ => None,
                })
                .collect();
            watches.push(Arc::new(Watch {
                partner: partner.clone(),
                urls: urls.clone(),
                set: c.partner_set.clone(),
                partner_height: c.partner_height,
                recorded_epoch: c.recorded_epoch,
                rate_ppb: c.rate_ppb,
                partner_unit: c.partner_unit,
                unit_height: c.unit_height,
                unhandled,
                entered: c.entered.clone(),
                in_flight: c.in_flight.keys().copied().collect(),
                entries,
                queued,
            }));
            for n in stale {
                core.pending().drop_corridor_number(partner, n);
            }
        }
        Ledger {
            chain_id: st.chain_id.clone(),
            epoch: st.epoch,
            today: st.calendar_epoch(st.epoch),
            term: st.params.min_maturity_epochs,
            watches,
        }
    }

    /// **Forget what the ledger is past**: the envelopes in flight and the
    /// things said for a number of the partner's line the ledger has handled
    /// (or that is below its watermark), for a page of it no number of which
    /// is still unhandled, and for a page of our sends none of which is still
    /// in flight, or the maps grow with every number the corridor ever
    /// handles.
    fn forget_past(&self, w: &Watch) {
        let past = |about: About<'_>| match about {
            About::Line(p, n) => p == w.partner && w.unhandled.binary_search(&n).is_err(),
            About::LinePage(p, from) => p == w.partner && !any_on_page(&w.unhandled, from),
            About::OursPage(p, from) => p == w.partner && !any_on_page(&w.in_flight, from),
        };
        held(&self.in_flight).retain(|duty, _| !duty.about().is_some_and(past));
        held(&self.said).retain(|t, _| !t.about().is_some_and(past));
        held(&self.absent).retain(|t| !t.about().is_some_and(past));
        held(&self.declined).retain(|(p, n)| !past(About::Line(p, *n)));
        held(&self.retry).retain(|(p, n), _| !past(About::Line(p, *n)));
        held(&self.refusing).retain(|(p, n), _| !past(About::Line(p, *n)));
    }

    /// Say `line` unless it is the line last said for `topic` and not long ago.
    pub(super) fn report(&self, topic: Topic, line: String) {
        let mut said = held(&self.said);
        let fresh = match said.get(&topic) {
            Some((last, at)) => *last != line || at.elapsed() >= RELOG_AFTER,
            None => true,
        };
        if fresh {
            (self.say)(&line);
            said.insert(topic, (line, Instant::now()));
        }
    }

    /// Forget what was last said for `topic`, so a fault that returns is said.
    pub(super) fn recovered(&self, topic: &Topic) {
        held(&self.said).remove(topic);
    }

    /// **The credential a read of `path` on the partner is signed with**, as
    /// this validator (`ReadCredential`), or `None` where this node signs
    /// nothing: no ring, or no key the ledger names at this height. Said once
    /// for the partner, since the partner then answers every page of sends
    /// and of mirrors 404, which reads as a partner with nothing to say.
    pub(super) fn credential(&self, w: &Watch, path: &str) -> Option<ReadCredential> {
        let ts = wall_secs();
        let nonce_hex = hex(&fresh_nonce());
        let message =
            crate::serve::viewer_auth_message(&w.partner, "GET", path, &crate::serve::body_digest(b""), ts, &nonce_hex);
        let signed = self.node.read_signer.get().and_then(|sign| sign(&message));
        let topic = Topic::Reader(w.partner.clone());
        match signed {
            Some((key, signature)) => {
                self.recovered(&topic);
                Some(ReadCredential { key, signature, ts, nonce_hex })
            }
            None => {
                self.report(
                    topic,
                    format!(
                        "corridors: {}: this node holds no consensus key the ledger names, so it cannot read the \
                         partner's sends and mirrors, which the partner serves to the validators it records; \
                         another validator's node must run this corridor",
                        w.partner
                    ),
                );
                None
            }
        }
    }

    /// Read `path` from the partner and turn what came back into evidence at
    /// `quorum`, signing the read as this validator where `signed` (a page of
    /// sends or of mirrors, the set, the unit). **A duty's read is signed so the
    /// partner charges it to this validator's own bucket**
    /// (`auth::corridor_partner`), not to this node's address, which the route
    /// reads this node makes for anonymous searchers spend: a flood of searches
    /// here would otherwise starve the set's confirmation until the record
    /// lapsed. Those route reads stay anonymous, so a search spends only the
    /// address's bucket. `None` where there is nothing to act on, with the
    /// reason said when it is a fault and not a partner that simply has no
    /// record. Where the update compares heights (a set, a unit), `floor` is
    /// the recorded height and the answers attested at or below it are set
    /// aside first (`set_aside_stale`), named once a height.
    pub(super) async fn evidence(
        &self,
        w: &Watch,
        path: &str,
        quorum: Quorum,
        topic: Topic,
        signed: bool,
        floor: Option<u64>,
    ) -> Option<Evidence> {
        let nonce = fresh_nonce();
        let credential = if signed { self.credential(w, path) } else { None };
        let asked = match (ask(&self.client, &w.urls, path, nonce, credential).await, floor) {
            (Asked::Heard { answers, faults }, Some(floor)) => {
                let (kept, stale) = set_aside_stale(&w.partner, &w.set, path, &nonce, answers, floor);
                self.say_stale(w, path, floor, &stale);
                Asked::Heard { answers: kept, faults }
            }
            (asked, _) => asked,
        };
        match asked {
            Asked::Absent { faults } => {
                self.recovered(&topic);
                // Some URLs said there is no such record and others failed:
                // the number is not there as far as anyone answered, and the
                // faults are said once for it, not refused at every poll.
                if !faults.is_empty() && held(&self.absent).insert(topic.clone()) {
                    (self.say)(&format!(
                        "corridors: {}: {path}: absent where it answered; failed elsewhere: {}",
                        w.partner,
                        faults.join("; ")
                    ));
                }
                None
            }
            Asked::Heard { answers, faults } => match assemble(&w.partner, &w.set, path, &nonce, answers, quorum) {
                Ok(evidence) => {
                    self.recovered(&topic);
                    Some(evidence)
                }
                Err(why) => {
                    let mut line = format!("corridors: {}: {path}: refused: {why}", w.partner);
                    if !faults.is_empty() {
                        line.push_str(&format!(" [{}]", faults.join("; ")));
                    }
                    self.report(topic, line);
                    None
                }
            },
        }
    }

    /// Name the validators set aside as stale for `path`, each once while the
    /// recorded height stays `floor`: a lagging validator is a fault of the
    /// partner's to report, and a line every poll would bury the rest.
    fn say_stale(&self, w: &Watch, path: &str, floor: u64, stale: &[Key]) {
        if stale.is_empty() {
            return;
        }
        let fresh: Vec<String> = {
            let mut said = held(&self.stale);
            let entry = said
                .entry((w.partner.clone(), path.to_string()))
                .or_insert_with(|| (floor, BTreeSet::new()));
            if entry.0 != floor {
                *entry = (floor, BTreeSet::new());
            }
            stale.iter().filter(|key| entry.1.insert(**key)).map(hex32).collect()
        };
        if !fresh.is_empty() {
            (self.say)(&format!(
                "corridors: {}: {path}: set aside as attested at or below the recorded partner height {floor}, which \
                 no update may carry: {}",
                w.partner,
                fresh.join(", ")
            ));
        }
    }

    /// Whether an envelope this service submitted for `duty` is still waiting
    /// for a block. One that is not is asked what became of it: a refusal at
    /// commit is said with its code (a forward's once, and rested,
    /// `forward_refused`), and the duty is free to be built again if the
    /// ledger still wants it.
    pub(super) fn waiting(&self, duty: &Duty, partner: &str) -> bool {
        let hash = held(&self.in_flight).get(duty).copied();
        let Some(hash) = hash else { return false };
        let (pending, outcome) = {
            let core = self.node.lock();
            (core.tx_pending(&hash), core.tx_outcome(&hash))
        };
        if pending {
            return true;
        }
        held(&self.in_flight).remove(duty);
        let topic = Topic::Duty(duty.clone());
        match (outcome, duty) {
            (Some(Err(e)), Duty::Forward(p, n)) => self.forward_refused(p, *n, e.0, "at commit"),
            (Some(Err(e)), _) => self.report(
                topic,
                format!("corridors: {partner}: {duty:?}: the ledger refused it at commit: {} ({})", e.0, hex32(&hash)),
            ),
            (Some(Ok(())), _) => self.recovered(&topic),
            (None, _) => {}
        }
        false
    }
}
