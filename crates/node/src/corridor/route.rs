//! The routes through the open corridors: the answers a search for a path gives,
//! the caches that remember them, and the reads that fill them.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use edet_state::corridor::path_safe;
use edet_state::types::{CorridorStatus, Key};
use edet_state::State;

use crate::serve::Node;

use super::judge::{attested_deep, attested_onward, DeepHop};
use super::read::{ask, fresh_nonce, Asked};
use super::service::{Service, Topic};
use super::{
    corridor_row_path, held, PartnerRate, MAX_ROUTE_FANOUT, ROUTE_CACHE_BYTES, ROUTE_CACHE_ENTRIES, ROUTE_CACHE_SECS,
    ROUTE_ENTRY_BYTES,
};

/// **One way a route search found to a destination**: through `partner`, a
/// partner this ledger holds an open corridor to, whose corridor to the
/// destination is open with its forwarding dial on. `rate_ppb` is this
/// ledger's rate for its corridor to the partner (the ledger's);
/// `partner_rate_ppb` the partner's rate for its corridor to us and
/// `onward_rate_ppb` the destination's rate for its corridor to the partner,
/// each a node's word (this node's, the partner's) or `null`, which a wallet
/// shows as an estimate. **A way two partners deep** also names `next`, the
/// partner's own partner that forwards to the destination, and `next_rate_ppb`,
/// `next`'s rate for its corridor to the partner (the partner's node's word);
/// `onward_rate_ppb` is then the destination's rate for its corridor to
/// `next`. Both are absent from a way one partner deep.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct RouteVia {
    pub partner: String,
    pub rate_ppb: u64,
    pub partner_rate_ppb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_rate_ppb: Option<u64>,
    pub onward_rate_ppb: Option<u64>,
}

/// **`GET /corridor/route?to=<chain>`**: whether this ledger holds an open
/// corridor to `to` (`direct`), and the partners a payment may go through to
/// reach it (`via`, in partner id order, then `next`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct RouteAnswer {
    pub to: String,
    pub direct: bool,
    pub via: Vec<RouteVia>,
}

/// Whether this ledger holds an open corridor to `to`.
fn direct_to(st: &State, to: &str) -> bool {
    st.corridors.get(to).is_some_and(|c| c.status == CorridorStatus::Open)
}

/// **A route search on `node`** (`/corridor/route`): its corridor service's
/// (`Service::route_to`, `hops` partners deep: 1 or 2), or, on a node that
/// runs none, whether its ledger holds an open corridor to `to` and no partner
/// to go through.
pub async fn route_on(node: &Arc<Node>, to: &str, hops: u8) -> RouteAnswer {
    match node.corridor_service.get().and_then(std::sync::Weak::upgrade) {
        Some(service) => service.route_to(to, hops).await,
        None => RouteAnswer { to: to.to_string(), direct: direct_to(&node.lock().replica.state, to), via: Vec::new() },
    }
}

/// **How many reads a route search to `to`, `hops` partners deep, would make**
/// on `node`: the partners whose answer is not cached, and at 2 hops the
/// partners whose deeper answer is not cached either (it is not known whether
/// the first level will find nothing), none on a node that runs no service or
/// for a chain id a path cannot carry (`serve::http::route_cost` prices it).
pub fn route_reads(node: &Arc<Node>, to: &str, hops: u8) -> usize {
    if !path_safe(to) {
        return 0;
    }
    node.corridor_service
        .get()
        .and_then(std::sync::Weak::upgrade)
        .map_or(0, |service| service.route_reads(to, hops))
}

/// A route search's cached answers, by partner and destination: when each
/// was heard, and the destination's rate toward the partner where the
/// partner forwards there (`None` where it does not).
pub(super) type RouteCache = Cached<Option<Option<u64>>>;

/// What a route cache holds: by partner and destination, when each answer
/// was heard and what it said, and the bytes the answers weigh (`Weigh`),
/// kept as they come and go so a bound costs no walk.
pub(super) struct Cached<V> {
    pub(super) entries: BTreeMap<(String, String), (Instant, V)>,
    pub(super) bytes: usize,
}

impl<V> Default for Cached<V> {
    fn default() -> Self {
        Self { entries: BTreeMap::new(), bytes: 0 }
    }
}

/// The bytes an answer a route cache keeps holds on the heap, beyond its
/// entry's fixed cost (`ROUTE_ENTRY_BYTES`).
pub(super) trait Weigh {
    fn weight(&self) -> usize;
}

impl Weigh for Option<Option<u64>> {
    fn weight(&self) -> usize {
        0
    }
}

impl Weigh for Vec<DeepHop> {
    fn weight(&self) -> usize {
        self.iter().map(|h| std::mem::size_of::<DeepHop>() + h.next.len()).sum()
    }
}

/// What one entry of a route cache weighs, its key included.
pub(super) fn entry_weight<V: Weigh>(key: &(String, String), value: &V) -> usize {
    ROUTE_ENTRY_BYTES + key.0.len() + key.1.len() + value.weight()
}

/// A route search's cached deeper answers (`deep_route`), by partner and
/// destination, apart from `RouteCache`'s: when each was heard, and the
/// partner's partners that forward to the destination (none where none do).
pub(super) type DeepRouteCache = Cached<Vec<DeepHop>>;

/// What a route search needs of a partner it asks: its URLs, the set this
/// ledger records for it, and this ledger's rate for the corridor.
struct RoutePartner {
    partner: String,
    urls: Vec<String>,
    set: Vec<(Key, u64)>,
    rate_ppb: u64,
}

impl Service {
    // ------------------------------------------------------------ 6. route --

    /// **The partners a route search to `to` asks**: the configured partners
    /// this ledger holds an open corridor to, `to` itself left out, in id
    /// order, at most `MAX_ROUTE_FANOUT`; none for this chain's own id.
    fn route_partners(&self, to: &str) -> Vec<RoutePartner> {
        let core = self.node.lock();
        let st = &core.replica.state;
        if to == st.chain_id {
            return Vec::new();
        }
        self.cfg
            .partners
            .iter()
            .filter(|(p, _)| p.as_str() != to)
            .filter_map(|(p, urls)| {
                let c = st.corridors.get(p).filter(|c| c.status == CorridorStatus::Open)?;
                Some(RoutePartner {
                    partner: p.clone(),
                    urls: urls.clone(),
                    set: c.partner_set.clone(),
                    rate_ppb: c.rate_ppb,
                })
            })
            .take(MAX_ROUTE_FANOUT)
            .collect()
    }

    /// A partner's answer for `to`, where one younger than `ROUTE_CACHE_SECS`
    /// is kept.
    fn cached_route(&self, partner: &str, to: &str) -> Option<Option<Option<u64>>> {
        held(&self.routes)
            .entries
            .get(&(partner.to_string(), to.to_string()))
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(ROUTE_CACHE_SECS))
            .map(|(_, onward)| *onward)
    }

    /// A partner's deeper answer for `to`, where one younger than
    /// `ROUTE_CACHE_SECS` is kept.
    fn cached_deep(&self, partner: &str, to: &str) -> Option<Vec<DeepHop>> {
        held(&self.deep_routes)
            .entries
            .get(&(partner.to_string(), to.to_string()))
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(ROUTE_CACHE_SECS))
            .map(|(_, hops)| hops.clone())
    }

    /// How many reads a route search to `to`, `hops` partners deep, makes now:
    /// the partners whose answer is not cached, and at 2 hops the partners
    /// whose deeper answer is not cached either.
    pub fn route_reads(&self, to: &str, hops: u8) -> usize {
        let partners = self.route_partners(to);
        let shallow = partners.iter().filter(|p| self.cached_route(&p.partner, to).is_none()).count();
        let deep =
            if hops >= 2 { partners.iter().filter(|p| self.cached_deep(&p.partner, to).is_none()).count() } else { 0 };
        shallow + deep
    }

    /// Keep an answer under `key`, the oldest dropped past `ROUTE_CACHE_ENTRIES`
    /// answers or `ROUTE_CACHE_BYTES` bytes (an answer heavier than the whole
    /// bound is not kept).
    pub(super) fn remember<V: Weigh>(cache: &Mutex<Cached<V>>, key: (String, String), value: V) {
        let mut cache = held(cache);
        let weight = entry_weight(&key, &value);
        if let Some((_, old)) = cache.entries.insert(key.clone(), (Instant::now(), value)) {
            cache.bytes = cache.bytes.saturating_sub(entry_weight(&key, &old));
        }
        cache.bytes = cache.bytes.saturating_add(weight);
        while cache.entries.len() > ROUTE_CACHE_ENTRIES || cache.bytes > ROUTE_CACHE_BYTES {
            let oldest = cache.entries.iter().min_by_key(|(_, (at, _))| *at).map(|(key, _)| key.clone());
            let Some(key) = oldest else { break };
            if let Some((_, gone)) = cache.entries.remove(&key) {
                cache.bytes = cache.bytes.saturating_sub(entry_weight(&key, &gone));
            }
        }
    }

    /// **How this node would reach `to`** (`/corridor/route`): `direct` where
    /// its ledger holds an open corridor to it, and `via` each partner
    /// (`route_partners`) whose row for its corridor to `to`, read
    /// anonymously at `/corridors/<to>` and attested by more than a third of
    /// the set this ledger records for it (`attested_onward`), says it is open
    /// with its forwarding dial on: this ledger's rate for the corridor to the
    /// partner, the partner's rate toward us as this node last saw it, and the
    /// destination's rate toward the partner as the partner's node last saw
    /// it. Each partner's answer is kept `ROUTE_CACHE_SECS` (the oldest
    /// dropped past `ROUTE_CACHE_ENTRIES` or `ROUTE_CACHE_BYTES`); a read that
    /// clears nothing is not kept, and is said once for the partner. **At `hops` 2, where `direct`
    /// is false and no partner forwards to `to`, the search goes one partner
    /// deeper** (`deep_via`).
    pub async fn route_to(&self, to: &str, hops: u8) -> RouteAnswer {
        let direct = direct_to(&self.node.lock().replica.state, to);
        let partners = self.route_partners(to);
        let path = corridor_row_path(to);
        let mut onward: BTreeMap<String, Option<Option<u64>>> = BTreeMap::new();
        let mut tasks = tokio::task::JoinSet::new();
        for p in &partners {
            if let Some(cached) = self.cached_route(&p.partner, to) {
                onward.insert(p.partner.clone(), cached);
                continue;
            }
            let (client, path, to) = (self.client.clone(), path.clone(), to.to_string());
            let (partner, urls, set) = (p.partner.clone(), p.urls.clone(), p.set.clone());
            tasks.spawn(async move {
                let nonce = fresh_nonce();
                let heard = match ask(&client, &urls, &path, nonce, None).await {
                    Asked::Absent { .. } => Ok(None),
                    Asked::Heard { answers, faults } => attested_onward(&partner, &set, &path, &nonce, &to, answers)
                        .map_err(|why| {
                            let mut line = format!("corridors: {partner}: {path}: a route search: {why}");
                            if !faults.is_empty() {
                                line.push_str(&format!(" [{}]", faults.join("; ")));
                            }
                            line
                        }),
                };
                (partner, heard)
            });
        }
        while let Some(done) = tasks.join_next().await {
            match done {
                Ok((partner, Ok(heard))) => {
                    self.recovered(&Topic::Route(partner.clone()));
                    Self::remember(&self.routes, (partner.clone(), to.to_string()), heard);
                    onward.insert(partner, heard);
                }
                Ok((partner, Err(line))) => self.report(Topic::Route(partner), line),
                Err(e) => (self.say)(&format!("corridors: a route search's read failed: {e}")),
            }
        }
        let seen = held(&self.node.partner_rates).clone();
        let mut via: Vec<RouteVia> = partners
            .iter()
            .filter_map(|p| {
                let onward_rate_ppb = (*onward.get(&p.partner)?)?;
                Some(RouteVia {
                    partner: p.partner.clone(),
                    rate_ppb: p.rate_ppb,
                    partner_rate_ppb: seen.get(&p.partner).map(|r| r.rate_ppb),
                    next: None,
                    next_rate_ppb: None,
                    onward_rate_ppb,
                })
            })
            .collect();
        if hops >= 2 && !direct && via.is_empty() {
            via = self.deep_via(to, &partners, &seen).await;
        }
        RouteAnswer { to: to.to_string(), direct, via }
    }

    /// **The ways two partners deep to `to`**: each partner's own node is asked
    /// for its plain search (`/corridor/route?to=<to>`, no `hops`, so it
    /// searches one level only), at every URL the operator configured for it,
    /// with a fresh nonce, and its answer must be attested by more than a
    /// third of the set this ledger records for it (`attested_deep`). One way
    /// for each (partner, next) found, in that order. Each partner's answer is
    /// kept `ROUTE_CACHE_SECS` under a key of its own, a read that clears
    /// nothing is not kept and is said once for the partner; the read waits
    /// `DEEP_READ_TIMEOUT`.
    async fn deep_via(
        &self,
        to: &str,
        partners: &[RoutePartner],
        seen: &BTreeMap<String, PartnerRate>,
    ) -> Vec<RouteVia> {
        let ours = self.node.lock().replica.state.chain_id.clone();
        let path = format!("/corridor/route?to={to}");
        let mut deeper: BTreeMap<String, Vec<DeepHop>> = BTreeMap::new();
        let mut tasks = tokio::task::JoinSet::new();
        for p in partners {
            if let Some(cached) = self.cached_deep(&p.partner, to) {
                deeper.insert(p.partner.clone(), cached);
                continue;
            }
            let (client, path, ours, to) = (self.deep_client.clone(), path.clone(), ours.clone(), to.to_string());
            let (partner, urls, set) = (p.partner.clone(), p.urls.clone(), p.set.clone());
            tasks.spawn(async move {
                let nonce = fresh_nonce();
                let heard = match ask(&client, &urls, &path, nonce, None).await {
                    Asked::Absent { .. } => Ok(Vec::new()),
                    Asked::Heard { answers, faults } => {
                        attested_deep(&partner, &set, &path, &nonce, &ours, &to, answers).map_err(|why| {
                            let mut line = format!("corridors: {partner}: {path}: a deeper route search: {why}");
                            if !faults.is_empty() {
                                line.push_str(&format!(" [{}]", faults.join("; ")));
                            }
                            line
                        })
                    }
                };
                (partner, heard)
            });
        }
        while let Some(done) = tasks.join_next().await {
            match done {
                Ok((partner, Ok(heard))) => {
                    self.recovered(&Topic::Route(partner.clone()));
                    Self::remember(&self.deep_routes, (partner.clone(), to.to_string()), heard.clone());
                    deeper.insert(partner, heard);
                }
                Ok((partner, Err(line))) => self.report(Topic::Route(partner), line),
                Err(e) => (self.say)(&format!("corridors: a route search's read failed: {e}")),
            }
        }
        let mut via: Vec<RouteVia> = partners
            .iter()
            .flat_map(|p| {
                let hops = deeper.get(&p.partner).cloned().unwrap_or_default();
                let partner_rate_ppb = seen.get(&p.partner).map(|r| r.rate_ppb);
                hops.into_iter().map(move |h| RouteVia {
                    partner: p.partner.clone(),
                    rate_ppb: p.rate_ppb,
                    partner_rate_ppb,
                    next: Some(h.next),
                    next_rate_ppb: h.next_rate_ppb,
                    onward_rate_ppb: h.onward_rate_ppb,
                })
            })
            .collect();
        via.sort_by(|a, b| (&a.partner, &a.next).cmp(&(&b.partner, &b.next)));
        via
    }
}
