//! A dedup-aware FIFO mempool. Transactions are peeked (not consumed) when a
//! block is built, and removed when a block commits them or when the proposer
//! finds they can never be applied — so a proposal that fails to reach quorum
//! loses nothing. Admission (membership gate, per-account rate limits) belongs
//! to the networking layer's CheckTx-equivalent; this structure orders,
//! de-duplicates, and holds each signer to a share once it fills.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::block::{Block, SignedTx};

#[derive(Default)]
pub struct Mempool {
    queue: VecDeque<(SignedTx, [u8; 32])>,
    /// Every queued hash, and the signer it is counted against.
    queued: HashMap<[u8; 32], Vec<u8>>,
    /// The canonical key (`SignedTx::canonical_hash`) of every queued
    /// envelope, and the hash it is queued under: one envelope is held once
    /// whatever order its signatures were assembled in.
    canon: HashMap<[u8; 32], [u8; 32]>,
    /// The canonical key of each queued hash, so leaving the queue by any door
    /// frees it.
    canon_of: HashMap<[u8; 32], [u8; 32]>,
    /// How many queued entries each signer holds.
    held: HashMap<Vec<u8>, usize>,
    /// Recently committed canonical keys, bounded, to reject re-gossip of
    /// applied txs.
    seen: VecDeque<[u8; 32]>,
    seen_set: HashSet<[u8; 32]>,
    /// The evidence key (`crank_key`) of every queued corridor crank, and the
    /// hash of the envelope holding it.
    cranks: HashMap<[u8; 32], [u8; 32]>,
    /// The evidence key of each queued envelope that has one, so leaving the
    /// queue by any door frees it.
    crank_of: HashMap<[u8; 32], [u8; 32]>,
    /// The evidence keys of corridor cranks a committed block refused, with
    /// the height of the block, oldest first (`remember_refused`).
    refused: VecDeque<([u8; 32], u64)>,
    /// The same keys, each at the height it was last refused.
    refused_at: HashMap<[u8; 32], u64>,
    /// The id (`SignedTx::id`) of every envelope this node's proposer left out
    /// of a block (`exclude`), with the last epoch of its window and the share
    /// it is counted in.
    excluded: HashMap<[u8; 32], (u64, Vec<u8>)>,
    /// Each share's left-out ids, oldest first.
    excluded_by: HashMap<Vec<u8>, VecDeque<[u8; 32]>>,
    /// The epoch `forget_excluded_before` last read.
    excluded_epoch: u64,
    /// **What a read is told of the queue without the node lock**
    /// (`serve::core::ReadSide`): every queued hash with the keys that signed
    /// it, kept in step at the one door in (`admit`) and the one out
    /// (`release`).
    view: Arc<Mutex<Queued>>,
}

/// **The queue as a read sees it** (`Mempool::view`): each queued hash and
/// the keys that signed its envelope, which is what `/tx/outcome` answers
/// "pending" from and to whom (`views::tx_outcome`).
#[derive(Default)]
pub struct Queued {
    signers: BTreeMap<[u8; 32], Arc<[edet_state::types::Key]>>,
}

impl Queued {
    /// The keys that signed the queued envelope `h`, if it is queued.
    pub fn signers_of(&self, h: &[u8; 32]) -> Option<Arc<[edet_state::types::Key]>> {
        self.signers.get(h).cloned()
    }

    /// How many envelopes are queued.
    pub fn len(&self) -> usize {
        self.signers.len()
    }

    /// Whether nothing is queued.
    pub fn is_empty(&self) -> bool {
        self.signers.is_empty()
    }
}

/// Committed and evicted envelopes remembered, the most (`Mempool::seen_len`).
pub const SEEN_CAP: usize = 4096;

/// **How many blocks a corridor crank refused at commit is turned away**:
/// about a minute of blocks on an idle chain, the rest the service gives a
/// refused forward (`corridor::FORWARD_RETRY`). Nobody signs a crank, so a
/// body the ledger refused, freed from the queue at its commit, was admitted
/// again under a fresh nonce at the next block, every block, each spending the
/// corridor's crank bucket and a slot of the block.
pub const REFUSED_CRANK_BLOCKS: u64 = 60;

/// The most refused cranks remembered at once; past it the oldest go first.
pub const REFUSED_CRANK_CAP: usize = 4096;

/// **How many envelopes a proposer left out are remembered for one signer**
/// (`Mempool::exclude`), counted in the canonical signer's share as the queue
/// counts it (`core::tx_rate_key`). Each is refused at the ingress until its
/// window ends (`ET-ING-006`); kept in the queue instead, it would be run
/// again by this proposer at every height of its window, and it pays no bond,
/// since it never commits. Past its share a signer's oldest is forgotten, and
/// a copy of it sent again is left out again, at the price of a dry run: what
/// one signer leaves out never pushes out another's.
pub const EXCLUDED_PER_SIGNER: usize = 16;

/// The most left-out envelopes remembered at once, 256 signers at their
/// share; past it the signer holding the most forgets its oldest.
pub const EXCLUDED_CAP: usize = 4096;

/// **What a corridor crank is, apart from the envelope that carries it**: its
/// kind, the partner, the number it names (a forward's; zero for the others),
/// and the path and SHA-256 of the evidence body it acts on. Nobody signs a
/// crank, so its envelope nonce is free to anyone, and the envelope hash tells
/// two copies of one refusal apart that `apply` will not (`ET-COR-003`): the
/// queue holds one entry per key. `None` for every transaction that is no such
/// crank, whose envelope is its own signers' to repeat.
///
/// **The body alone decides a refusal, a settlement and a forward**: `apply`
/// reads the page the body carries and asks of the attestations only that
/// they name recorded validators, once each, with a quorum of the recorded
/// power, which the ingress asks too (`corridor::screen_crank`), and never
/// reads the height they name. Two copies that clear the ingress have the same
/// effect. **A set update and a unit update are keyed on the smallest height
/// they name as well** (`corridor::height_min`): a copy is stale when that
/// height is not past the recorded one, so a copy of the same body at another
/// height may be refused where this one applies, and keyed on the body alone
/// the copy that cannot apply would hold the key against the one that can.
/// Who attested is no part of the key: the ingress refuses a set update whose
/// attesters do not vouch for the set it names (`ET-COR-010`), so every copy of
/// one body and height that clears it applies alike, and the subsets of one
/// evidence's attesters are one entry, not a variant each. The signature bytes
/// and the nonce are no part of the key either: copies of one evidence under
/// any envelope nonce are one entry.
pub(crate) fn crank_key(tx: &edet_state::Tx) -> Option<[u8; 32]> {
    use edet_state::Tx;
    let (kind, partner, n, evidence) = match tx {
        Tx::CorridorRefuse { partner, evidence } => (1u8, partner, 0, evidence),
        Tx::CorridorSettle { partner, evidence } => (2, partner, 0, evidence),
        Tx::CorridorSetUpdate { partner, evidence } => (3, partner, 0, evidence),
        Tx::CorridorPartnerUnit { partner, evidence } => (4, partner, 0, evidence),
        Tx::CorridorForward { partner, n, evidence } => (5, partner, *n, evidence),
        _ => return None,
    };
    let mut bytes = Vec::with_capacity(64 + partner.len() + evidence.path.len());
    bytes.push(kind);
    bytes.extend_from_slice(&(partner.len() as u64).to_le_bytes());
    bytes.extend_from_slice(partner.as_bytes());
    bytes.extend_from_slice(&n.to_le_bytes());
    bytes.extend_from_slice(&(evidence.path.len() as u64).to_le_bytes());
    bytes.extend_from_slice(evidence.path.as_bytes());
    bytes.extend_from_slice(&edet_state::attest::body_hash(&evidence.body));
    if matches!(tx, Tx::CorridorSetUpdate { .. } | Tx::CorridorPartnerUnit { .. }) {
        bytes.extend_from_slice(&edet_state::corridor::height_min(evidence).unwrap_or(0).to_le_bytes());
    }
    Some(crate::block::sha256(&bytes))
}

/// Hard cap on queued (uncommitted) transactions: bounds this node's
/// memory and the batch a malicious or careless flood could force it to
/// carry, independent of any per-signer rate limiting upstream. A cluster
/// that is genuinely this backed up needs faster blocks or more capacity —
/// not an unbounded queue.
const MAX_QUEUE_LEN: usize = 8192;

/// Where the queue stops being first-come: past it, a signer holds at most
/// `MAX_PER_SIGNER_WHEN_FULL` entries.
const HIGH_WATER: usize = MAX_QUEUE_LEN * 3 / 4;

/// **One signer's share of a mempool past its high-water mark.**
///
/// A bound shared by every party is a lever for the first party to fill it.
/// First-come up to the cap, the queue answered `queued: false` to every honest
/// `/tx` on every node once about 130 seated keys had each spent one burst of
/// their own bucket (`core::TX_BUCKET_CAPACITY`, 64): the per-signer bucket
/// bounds a RATE, and 130 rates fill a stock. So past `HIGH_WATER` a signer
/// holding its share is refused, and at the cap a signer under its share takes
/// the newest entry of whoever holds most above theirs — the signer that filled
/// the queue yields, never the one arriving. Filling it against that takes a
/// signer per share of the whole queue, 512 seated keys at the cap, and a seat
/// is a stock priced in the cut. The pending pool holds its initiators the
/// same way (`edet_view::pending`, sixteen entries a member when full).
///
/// The signer is the CANONICAL one (`core::tx_rate_key`, the smallest member
/// id among the keys that resolve), so the assembler of an envelope does not
/// choose whose share it spends.
const MAX_PER_SIGNER_WHEN_FULL: usize = 16;

/// **One signer's share of a mempool below its high-water mark**: two full
/// blocks of entries (`block::MAX_TXS_PER_BLOCK`), a sixth of the mark.
///
/// The bucket bounds a RATE (`core::TX_BUCKET_CAPACITY`, 64, refilled at
/// sixteen a second), and a queue a signer is let fill at that rate is a stock
/// it holds: one member alone held every entry up to the high-water mark, each
/// up to the bytes an envelope may weigh, so the queue was first-come for
/// nobody else until the share past the mark began. A wallet holds a handful
/// at a time.
const MAX_PER_SIGNER: usize = 2 * crate::block::MAX_TXS_PER_BLOCK;

/// Why the mempool did not queue an envelope (`Mempool::admit`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Its hash could not be computed.
    Unhashable,
    /// Queued already, or committed a moment ago.
    Duplicate,
    /// Its signer holds its share of the queue.
    Share,
    /// The queue is full and no signer holds more than its share to give way.
    Full,
}

impl Mempool {
    /// Queue a transaction counted against the first key it names, or against
    /// one shared bucket for an envelope naming none (a crank): `push_as` for
    /// an ingress that knows the canonical signer. No-op if already queued,
    /// recently committed, or refused its share. Returns true if newly accepted
    /// (worth gossiping to peers).
    pub fn push(&mut self, tx: SignedTx) -> bool {
        let owner = tx.signers.first().map(|k| k.to_vec()).unwrap_or_else(|| b"__crank__".to_vec());
        self.push_as(tx, owner)
    }

    /// Queue a transaction counted against `owner`'s share
    /// (`MAX_PER_SIGNER`, and `MAX_PER_SIGNER_WHEN_FULL` past the high-water
    /// mark).
    pub fn push_as(&mut self, tx: SignedTx, owner: Vec<u8>) -> bool {
        self.admit(tx, owner).is_ok()
    }

    /// `push_as`, saying why an envelope was not queued: what the ingress
    /// names to the member who sent it (`serve::refusal`).
    pub fn admit(&mut self, tx: SignedTx, owner: Vec<u8>) -> Result<(), Refusal> {
        let h = tx.hash().map_err(|_| Refusal::Unhashable)?;
        let canon = tx.canonical_hash().map_err(|_| Refusal::Unhashable)?;
        if self.queued.contains_key(&h) || self.canon.contains_key(&canon) || self.seen_set.contains(&canon) {
            return Err(Refusal::Duplicate);
        }
        let crank = crank_key(&tx.tx);
        if crank.is_some_and(|k| self.cranks.contains_key(&k) || self.refused_at.contains_key(&k)) {
            return Err(Refusal::Duplicate);
        }
        let held = self.held.get(&owner).copied().unwrap_or(0);
        if held >= MAX_PER_SIGNER || (self.queue.len() >= HIGH_WATER && held >= MAX_PER_SIGNER_WHEN_FULL) {
            return Err(Refusal::Share);
        }
        if self.queue.len() >= MAX_QUEUE_LEN {
            let reclaimed = self.over_share_newest(&owner).ok_or(Refusal::Full)?;
            self.drop_queued(&reclaimed);
        }
        let signers: Arc<[edet_state::types::Key]> = tx.signers.clone().into();
        self.queue.push_back((tx, h));
        self.view_mut().signers.insert(h, signers);
        if let Some(k) = crank {
            self.cranks.insert(k, h);
            self.crank_of.insert(h, k);
        }
        self.queued.insert(h, owner.clone());
        self.canon.insert(canon, h);
        self.canon_of.insert(h, canon);
        *self.held.entry(owner).or_default() += 1;
        Ok(())
    }

    /// The newest entry of the signer holding the most above its share, other
    /// than `arriving`: what a full queue gives up for a signer under its share.
    fn over_share_newest(&self, arriving: &[u8]) -> Option<[u8; 32]> {
        let (hog, _) = self
            .held
            .iter()
            .filter(|&(owner, &n)| owner.as_slice() != arriving && n > MAX_PER_SIGNER_WHEN_FULL)
            .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))?;
        self.queue
            .iter()
            .rev()
            .find(|(_, h)| self.queued.get(h) == Some(hog))
            .map(|(_, h)| *h)
    }

    /// Take one entry out of the queue without remembering it: it was not
    /// committed, and its signer may queue it again.
    fn drop_queued(&mut self, h: &[u8; 32]) {
        self.queue.retain(|(_, x)| x != h);
        self.release(h);
    }

    /// Uncount `h` from the share it was counted in.
    fn release(&mut self, h: &[u8; 32]) {
        let Some(owner) = self.queued.remove(h) else { return };
        self.view_mut().signers.remove(h);
        if let Some(c) = self.canon_of.remove(h) {
            self.canon.remove(&c);
        }
        if let Some(k) = self.crank_of.remove(h) {
            self.cranks.remove(&k);
        }
        if let Some(n) = self.held.get_mut(&owner) {
            *n -= 1;
            if *n == 0 {
                self.held.remove(&owner);
            }
        }
    }

    /// Does the queue hold a corridor crank acting on this transaction's
    /// evidence (`crank_key`), under any envelope, or did a block refuse one
    /// in the last `REFUSED_CRANK_BLOCKS`? The ingress asks it before the
    /// crank's bucket and before a signature is checked.
    pub fn holds_crank_of(&self, tx: &edet_state::Tx) -> bool {
        crank_key(tx).is_some_and(|k| self.cranks.contains_key(&k) || self.refused_at.contains_key(&k))
    }

    /// **Remember the corridor cranks block `height` refused** (`crank_keys`
    /// of the envelopes whose outcome was a refusal), so for
    /// `REFUSED_CRANK_BLOCKS` blocks the same evidence is turned away at the
    /// ingress as a duplicate rather than admitted again under a fresh nonce,
    /// and forget what is older. At most `REFUSED_CRANK_CAP`, the oldest
    /// dropped first.
    pub fn remember_refused(&mut self, height: u64, crank_keys: impl IntoIterator<Item = [u8; 32]>) {
        for k in crank_keys {
            self.refused_at.insert(k, height);
            self.refused.push_back((k, height));
        }
        while let Some(&(k, at)) = self.refused.front() {
            if at.saturating_add(REFUSED_CRANK_BLOCKS) > height && self.refused.len() <= REFUSED_CRANK_CAP {
                break;
            }
            self.refused.pop_front();
            if self.refused_at.get(&k) == Some(&at) {
                self.refused_at.remove(&k);
            }
        }
    }

    /// How many refused cranks are remembered; never more than
    /// `REFUSED_CRANK_CAP`.
    pub fn refused_len(&self) -> usize {
        self.refused_at.len()
    }

    /// **An envelope this node's proposer left out of a block**
    /// (`replica::dry_run`): out of the queue under `h`, without the memory of
    /// a committed one, and its id `id` remembered in `owner`'s share until its
    /// window, the epoch `not_after_epoch`, ends (`EXCLUDED_PER_SIGNER`,
    /// `EXCLUDED_CAP`), so `was_excluded` refuses it at the ingress.
    pub fn exclude(&mut self, h: &[u8; 32], id: [u8; 32], not_after_epoch: u64, owner: Vec<u8>) {
        self.drop_queued(h);
        if self.excluded.contains_key(&id) {
            return;
        }
        let held = self.excluded_by.get(&owner).map_or(0, VecDeque::len);
        let yields = if held >= EXCLUDED_PER_SIGNER {
            Some(owner.clone())
        } else if self.excluded.len() >= EXCLUDED_CAP {
            self.excluded_by
                .iter()
                .filter(|(o, _)| **o != owner)
                .max_by(|a, b| a.1.len().cmp(&b.1.len()).then_with(|| b.0.cmp(a.0)))
                .map(|(o, _)| o.clone())
        } else {
            None
        };
        if let Some(who) = yields {
            if let Some(share) = self.excluded_by.get_mut(&who) {
                if let Some(old) = share.pop_front() {
                    self.excluded.remove(&old);
                }
                if share.is_empty() {
                    self.excluded_by.remove(&who);
                }
            }
        }
        self.excluded_by.entry(owner.clone()).or_default().push_back(id);
        self.excluded.insert(id, (not_after_epoch, owner));
    }

    /// Did this node's proposer leave out the envelope whose id is `id`, inside
    /// its window? The ingress asks it before the signer's bucket.
    pub fn was_excluded(&self, id: &[u8; 32]) -> bool {
        self.excluded.contains_key(id)
    }

    /// How many left-out envelopes are remembered; never more than
    /// `EXCLUDED_CAP`.
    pub fn excluded_len(&self) -> usize {
        self.excluded.len()
    }

    /// **Forget the left-out envelopes whose window closed before `epoch`**:
    /// the ledger refuses each as expired from then on (`ET-TX-002`), so the
    /// memory buys nothing. Read once an epoch, which only rises.
    pub fn forget_excluded_before(&mut self, epoch: u64) {
        if epoch <= self.excluded_epoch {
            return;
        }
        self.excluded_epoch = epoch;
        self.excluded.retain(|_, (last, _)| *last >= epoch);
        let kept = &self.excluded;
        self.excluded_by.retain(|_, share| {
            share.retain(|id| kept.contains_key(id));
            !share.is_empty()
        });
    }

    /// The envelope holding the queue's entry for a crank's evidence key
    /// (`crank_key`), if any: the hash a duty waits on when its own copy was
    /// refused as a duplicate of it.
    pub fn crank_holder(&self, key: &[u8; 32]) -> Option<[u8; 32]> {
        self.cranks.get(key).copied()
    }

    /// Is this hash currently queued (not yet committed)? Used by the
    /// `/tx/outcome` view to distinguish "still pending" from "never
    /// seen".
    pub fn contains(&self, h: &[u8; 32]) -> bool {
        self.queued.contains_key(h)
    }

    /// The keys that signed the envelope queued under `h`, if one is: who may
    /// be told that it is pending (`views::tx_outcome`).
    pub fn signers_of(&self, h: &[u8; 32]) -> Option<&[edet_state::types::Key]> {
        self.queued
            .contains_key(h)
            .then(|| self.queue.iter().find(|(_, x)| x == h))
            .flatten()
            .map(|(tx, _)| &tx.signers[..])
    }

    /// Does the queue hold this envelope, under the hash it carries or under
    /// the same signatures in another order (`SignedTx::canonical_hash`)? The
    /// ingress asks it before the signer's bucket, so a copy spends no token.
    pub fn holds(&self, tx: &SignedTx) -> bool {
        tx.hash().is_ok_and(|h| self.queued.contains_key(&h))
            || tx.canonical_hash().is_ok_and(|c| self.canon.contains_key(&c))
    }

    /// Every queued transaction with its content hash, oldest first, without
    /// removing any — what a proposer reads a batch out of
    /// (`serve::core::NodeCore::proposable_batch`).
    pub fn iter(&self) -> impl Iterator<Item = (&SignedTx, &[u8; 32])> {
        self.queue.iter().map(|(tx, h)| (tx, h))
    }

    /// Drop every transaction that a committed block applied, and remember it
    /// so re-gossip does not re-queue it. **A queued copy of a crank the block
    /// carried goes with it, whatever its nonce**: the number it names is
    /// handled by then and `apply` would refuse it (`ET-COR-003`), so it would
    /// only take block space.
    ///
    /// **An envelope a block carried is gone from the queue whatever order the
    /// block spells its signatures in** (`SignedTx::canonical_hash`): the copy
    /// assembled in another order is the same signed intent, and `apply` would
    /// refuse it (`ET-TX-REPLAY`).
    pub fn remove_committed(&mut self, block: &Block) {
        let canonical: HashSet<[u8; 32]> = block.txs.iter().filter_map(|stx| stx.canonical_hash().ok()).collect();
        let mut gone: HashSet<[u8; 32]> = canonical.iter().filter_map(|c| self.canon.get(c).copied()).collect();
        gone.extend(
            block
                .txs
                .iter()
                .filter_map(|stx| crank_key(&stx.tx))
                .filter_map(|k| self.cranks.get(&k).copied()),
        );
        self.forget(gone, canonical);
    }

    /// Drop transactions that can never be applied — a closed window, a
    /// recorded id, an envelope that authorises nothing — and remember them
    /// like committed ones, so a peer's re-gossip does not queue them again.
    pub fn evict(&mut self, hashes: &[[u8; 32]]) {
        self.forget(hashes.iter().copied().collect(), HashSet::new());
    }

    /// Take the queued hashes `gone` out of the queue and remember them, and
    /// the canonical keys `also` (envelopes a block carried that this queue
    /// may never have held), so a peer's re-gossip does not queue them again.
    fn forget(&mut self, gone: HashSet<[u8; 32]>, also: HashSet<[u8; 32]>) {
        if gone.is_empty() && also.is_empty() {
            return;
        }
        self.queue.retain(|(_, h)| !gone.contains(h));
        let mut remembered = also;
        for h in gone {
            remembered.extend(self.canon_of.get(&h).copied());
            self.release(&h);
        }
        for c in remembered {
            if self.seen_set.insert(c) {
                self.seen.push_back(c);
                if self.seen.len() > SEEN_CAP {
                    if let Some(old) = self.seen.pop_front() {
                        self.seen_set.remove(&old);
                    }
                }
            }
        }
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    /// **The queue as a read sees it, behind a lock of its own**
    /// (`Queued`): the node's read side holds this handle and answers from it
    /// without the node lock.
    pub fn view(&self) -> Arc<Mutex<Queued>> {
        self.view.clone()
    }

    /// The read view, for the two doors that change it. Poisoned, it is still
    /// whole: an insert or a removal either happened or did not.
    fn view_mut(&self) -> MutexGuard<'_, Queued> {
        self.view.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// How many committed or evicted envelopes are remembered to turn a
    /// re-gossip away; never more than `SEEN_CAP`.
    pub fn seen_len(&self) -> usize {
        self.seen.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// How many queued entries `owner` holds.
    #[cfg(test)]
    pub(crate) fn held_by(&self, owner: &[u8]) -> usize {
        self.held.get(owner).copied().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use edet_state::Tx;

    fn tx(contract: u64) -> SignedTx {
        SignedTx {
            tx: Tx::MarkExpired { contract },
            nonce: crate::block::counter_nonce(contract),
            not_after_epoch: 30,
            signers: vec![],
            signatures: vec![],
        }
    }

    fn signer(n: u64) -> Vec<u8> {
        n.to_le_bytes().to_vec()
    }

    /// **What a block refused is remembered for a window, and no more of it
    /// than the cap**: a key refused at height h is held through h + 59 and
    /// gone at h + 60; refused again it is held from the later height; past
    /// `REFUSED_CRANK_CAP` keys the oldest go first.
    #[test]
    fn a_refused_crank_is_remembered_for_a_window_and_no_more_than_the_cap() {
        let mut mp = Mempool::default();
        mp.remember_refused(10, [[1u8; 32]]);
        mp.remember_refused(10 + REFUSED_CRANK_BLOCKS - 1, []);
        assert_eq!(mp.refused_len(), 1, "held through the window");
        mp.remember_refused(10 + REFUSED_CRANK_BLOCKS - 1, [[1u8; 32]]);
        mp.remember_refused(10 + REFUSED_CRANK_BLOCKS, []);
        assert_eq!(mp.refused_len(), 1, "refused again, held from the later height");
        mp.remember_refused(10 + 2 * REFUSED_CRANK_BLOCKS - 1, []);
        assert_eq!(mp.refused_len(), 0, "and gone after it");
        let keys: Vec<[u8; 32]> = (0..REFUSED_CRANK_CAP as u32 + 10)
            .map(|i| {
                let mut k = [0u8; 32];
                k[..4].copy_from_slice(&i.to_le_bytes());
                k
            })
            .collect();
        mp.remember_refused(500, keys.clone());
        assert_eq!(mp.refused_len(), REFUSED_CRANK_CAP);
        assert!(!mp.refused_at.contains_key(&keys[0]) && mp.refused_at.contains_key(&keys[keys.len() - 1]));
    }

    #[test]
    fn the_queue_stops_growing_past_its_cap() {
        let mut mp = Mempool::default();
        for i in 0..MAX_QUEUE_LEN as u64 {
            assert!(mp.push_as(tx(i), signer(i)), "distinct tx {i} should be admitted below the cap");
        }
        assert_eq!(mp.len(), MAX_QUEUE_LEN);
        assert!(
            !mp.push_as(tx(MAX_QUEUE_LEN as u64), signer(u64::MAX)),
            "a queue at capacity, nobody over their share, must reject a new distinct tx"
        );
        assert_eq!(mp.len(), MAX_QUEUE_LEN, "the rejected tx must not have been queued");
    }

    /// **The queue says why it did not take an envelope**, and that reason is
    /// what the ingress names to the member who sent it (`serve::refusal`):
    /// held already, its signer at its share, the queue full with nobody over
    /// theirs.
    ///
    /// Mutation that bites: answer `Share` for the full queue in `admit`; the
    /// last assertion reads the signer's share where the queue is full.
    #[test]
    fn the_queue_names_why_it_did_not_take_an_envelope() {
        let mut mp = Mempool::default();
        assert_eq!(mp.admit(tx(0), signer(1)), Ok(()));
        assert_eq!(mp.admit(tx(0), signer(1)), Err(Refusal::Duplicate), "held already");
        for i in 1..MAX_PER_SIGNER as u64 {
            assert_eq!(mp.admit(tx(i), signer(1)), Ok(()));
        }
        assert_eq!(mp.admit(tx(9_999), signer(1)), Err(Refusal::Share), "its signer holds its share");

        let mut full = Mempool::default();
        for i in 0..MAX_QUEUE_LEN as u64 {
            assert_eq!(full.admit(tx(i), signer(i)), Ok(()));
        }
        assert_eq!(
            full.admit(tx(MAX_QUEUE_LEN as u64), signer(u64::MAX)),
            Err(Refusal::Full),
            "full, and nobody over its share to give way"
        );
    }

    /// **One envelope is queued once whatever order its signatures were
    /// assembled in.** `SignedTx::hash` covers the order, and the order is
    /// nobody's signed intent: a co-signer holding every signature queued the
    /// same envelope once per permutation. A block that carries one spelling
    /// takes the others out, and the spelling that was committed is turned away
    /// afterwards.
    ///
    /// Mutation that bites: key `admit` on `hash()` alone (take `canon` out of
    /// its duplicate test); the reversed copy is queued. Look the committed
    /// block up by `hash()` in `remove_committed`; the other spelling stays
    /// queued. Remember `hash()` instead of the canonical key in `forget`;
    /// the other spelling is queued again after the commit.
    #[test]
    fn one_envelope_is_queued_once_whatever_order_its_signatures_come_in() {
        let envelope = |keys: &[u8]| SignedTx {
            tx: Tx::MarkExpired { contract: 7 },
            nonce: crate::block::counter_nonce(7),
            not_after_epoch: 30,
            signers: keys.iter().map(|&k| [k; 32]).collect(),
            signatures: keys.iter().map(|&k| vec![k; 64]).collect(),
        };
        let forward = envelope(&[1, 2, 3]);
        let shuffled = envelope(&[3, 1, 2]);
        assert_ne!(forward.hash().unwrap(), shuffled.hash().unwrap(), "the hash covers the order");
        assert_eq!(forward.canonical_hash().unwrap(), shuffled.canonical_hash().unwrap());
        assert_ne!(
            forward.canonical_hash().unwrap(),
            envelope(&[1, 2, 4]).canonical_hash().unwrap(),
            "another signer is another envelope"
        );

        let mut mp = Mempool::default();
        assert_eq!(mp.admit(forward.clone(), signer(1)), Ok(()));
        assert!(mp.holds(&shuffled), "held, in whatever order it is asked");
        assert_eq!(mp.admit(shuffled.clone(), signer(1)), Err(Refusal::Duplicate), "the same envelope, reordered");
        assert_eq!(mp.len(), 1);

        // Committed in the other spelling: the queued one goes, and neither
        // spelling is admitted again.
        let block = crate::block::Block { height: 1, time_secs: 1, app_hash: [0; 32], txs: vec![shuffled.clone()] };
        mp.remove_committed(&block);
        assert_eq!(mp.len(), 0, "the queued spelling is taken out by the committed one");
        assert!(!mp.holds(&forward));
        assert_eq!(mp.admit(forward, signer(1)), Err(Refusal::Duplicate), "recently committed");
        assert_eq!(mp.admit(shuffled, signer(1)), Err(Refusal::Duplicate), "in either spelling");
        assert_eq!(mp.seen_len(), 1, "one envelope is one remembered entry");
    }

    /// **A corridor crank is queued once per piece of evidence**, whatever
    /// envelope nonce carries it, and its evidence is free again once the
    /// entry has left the queue by any door: committed, evicted, or reclaimed
    /// from a signer over its share.
    ///
    /// Mutation that bites: drop the crank key check from `admit`; the second
    /// envelope is queued. Drop the release in `release`; the evidence stays
    /// held after the entry is evicted.
    #[test]
    fn a_crank_is_held_once_per_piece_of_evidence_until_it_leaves() {
        use edet_state::types::Evidence;
        let crank = |nonce: u64, body: &[u8], n: u64| SignedTx {
            tx: Tx::CorridorForward {
                partner: "p".into(),
                n,
                evidence: Evidence { path: "/x".into(), body: body.to_vec(), nonce: [0; 16], attestations: vec![] },
            },
            nonce: crate::block::counter_nonce(nonce),
            not_after_epoch: 30,
            signers: vec![],
            signatures: vec![],
        };
        let mut mp = Mempool::default();
        let first = crank(1, b"page", 0);
        let first_hash = first.hash().expect("hash");
        assert_eq!(mp.admit(first, signer(1)), Ok(()));
        assert_eq!(mp.admit(crank(2, b"page", 0), signer(1)), Err(Refusal::Duplicate), "another nonce");
        assert_eq!(mp.admit(crank(3, b"page", 1), signer(1)), Ok(()), "another number");
        assert_eq!(mp.admit(crank(4, b"other", 0), signer(1)), Ok(()), "another body");
        assert!(mp.holds_crank_of(&crank(5, b"page", 0).tx));
        mp.evict(&[first_hash]);
        assert!(!mp.holds_crank_of(&crank(5, b"page", 0).tx), "free once the entry has left");
        assert_eq!(mp.admit(crank(6, b"page", 0), signer(1)), Ok(()));
        assert_eq!(mp.len(), 3);
    }

    /// **A set update and a unit update are one entry per smallest attested
    /// height; the other cranks are one entry per body.** The attesting keys,
    /// the signature bytes and the order the attestations are listed in are no
    /// part of the key, so the subsets of one evidence's attesters are one entry.
    ///
    /// Mutation that bites: put the attesters into `crank_key`, or take the
    /// height out of it; the subsets of attesters are entries of their own, or
    /// the copies at another height share a key.
    #[test]
    fn an_update_is_keyed_on_its_height_and_never_on_who_attested_it() {
        use edet_state::types::Evidence;
        let evidence = |attesters: &[(u8, u64)], sig: u8| Evidence {
            path: "/x".into(),
            body: b"page".to_vec(),
            nonce: [0; 16],
            attestations: attesters.iter().map(|&(k, h)| ([k; 32], h, [sig; 64])).collect(),
        };
        type Build = fn(Evidence) -> Tx;
        let kinds: [(&str, Build, bool); 5] = [
            ("set update", |evidence| Tx::CorridorSetUpdate { partner: "p".into(), evidence }, true),
            ("unit update", |evidence| Tx::CorridorPartnerUnit { partner: "p".into(), evidence }, true),
            ("refusal", |evidence| Tx::CorridorRefuse { partner: "p".into(), evidence }, false),
            ("settlement", |evidence| Tx::CorridorSettle { partner: "p".into(), evidence }, false),
            ("forward", |evidence| Tx::CorridorForward { partner: "p".into(), n: 0, evidence }, false),
        ];
        for (name, build, by_height) in kinds {
            let key = |attesters: &[(u8, u64)], sig: u8| crank_key(&build(evidence(attesters, sig))).expect("a crank");
            let base = key(&[(1, 9), (2, 9), (3, 9)], 0);
            assert_eq!(base, key(&[(3, 9), (1, 9), (2, 9)], 7), "{name}: order and signature bytes are no part of it");
            assert_eq!(base, key(&[(1, 9), (2, 9), (4, 9)], 0), "{name}: who attested is no part of it");
            assert_eq!(base, key(&[(1, 9), (4, 9)], 0), "{name}: nor how many");
            assert_eq!(
                base == key(&[(1, 12), (2, 12), (3, 12)], 0),
                !by_height,
                "{name}: another smallest height is another entry only where it decides the outcome"
            );
            assert_eq!(base, key(&[(1, 12), (2, 9), (3, 12)], 0), "{name}: the smallest height is what counts");
        }
    }

    /// **A block that carries one copy of a crank takes every other queued
    /// copy of its evidence out**, whatever envelope nonce carried it: the
    /// number is handled and `apply` would refuse the copy.
    ///
    /// Mutation that bites: take the `crank_key` extension out of
    /// `remove_committed`; the queued copy stays and is proposed again.
    #[test]
    fn a_block_carrying_a_crank_clears_its_other_queued_copies() {
        use edet_state::types::Evidence;
        let crank = |nonce: u64, body: &[u8]| SignedTx {
            tx: Tx::CorridorSettle {
                partner: "p".into(),
                evidence: Evidence { path: "/x".into(), body: body.to_vec(), nonce: [0; 16], attestations: vec![] },
            },
            nonce: crate::block::counter_nonce(nonce),
            not_after_epoch: 30,
            signers: vec![],
            signatures: vec![],
        };
        let mut mp = Mempool::default();
        assert_eq!(mp.admit(crank(1, b"page"), signer(1)), Ok(()));
        assert_eq!(mp.admit(crank(9, b"other"), signer(1)), Ok(()));
        let block = crate::block::Block { height: 1, time_secs: 1, app_hash: [0; 32], txs: vec![crank(2, b"page")] };
        mp.remove_committed(&block);
        assert_eq!(mp.len(), 1, "the copy of the committed evidence is gone");
        assert!(!mp.holds_crank_of(&crank(3, b"page").tx));
        assert!(mp.holds_crank_of(&crank(3, b"other").tx), "another piece of evidence stays");
        assert_eq!(mp.admit(crank(4, b"page"), signer(1)), Ok(()), "the evidence is free again");
    }

    /// **What a proposer left out is remembered in a share per signer, until
    /// its window ends**: out of the queue, refused while remembered, a
    /// signer past its share forgetting its own oldest and never another's,
    /// the whole memory at its cap taking from the signer holding the most,
    /// and every entry forgotten once the epoch passes its window.
    ///
    /// Mutation that bites: count every exclusion in one share (`exclude`
    /// ignoring `owner`); the second signer's entry is forgotten by the first
    /// signer's overflow.
    #[test]
    fn a_left_out_envelope_is_remembered_in_its_signers_share_until_its_window_ends() {
        let id = |n: u32| {
            let mut k = [0u8; 32];
            k[..4].copy_from_slice(&n.to_le_bytes());
            k
        };
        let mut mp = Mempool::default();
        let queued = tx(1);
        let h = queued.hash().expect("hash");
        assert!(mp.push_as(queued, signer(1)));
        mp.exclude(&h, id(0), 30, signer(1));
        assert!(!mp.contains(&h) && mp.is_empty(), "out of the queue");
        assert!(mp.was_excluded(&id(0)));
        mp.exclude(&[9; 32], id(1_000), 40, signer(2));
        for n in 1..=EXCLUDED_PER_SIGNER as u32 {
            mp.exclude(&[9; 32], id(n), 30, signer(1));
        }
        assert!(!mp.was_excluded(&id(0)), "a signer past its share forgets its own oldest");
        assert!(mp.was_excluded(&id(1)) && mp.was_excluded(&id(EXCLUDED_PER_SIGNER as u32)));
        assert!(mp.was_excluded(&id(1_000)), "and never another signer's");
        assert_eq!(mp.excluded_len(), EXCLUDED_PER_SIGNER + 1);

        mp.forget_excluded_before(31);
        assert_eq!(mp.excluded_len(), 1, "a window that closed is forgotten");
        assert!(mp.was_excluded(&id(1_000)), "one still open is not");
        mp.forget_excluded_before(41);
        assert_eq!(mp.excluded_len(), 0);

        let mut full = Mempool::default();
        for n in 0..EXCLUDED_CAP as u32 {
            full.exclude(&[9; 32], id(n), 30, signer(u64::from(n) % 256));
        }
        full.exclude(&[9; 32], id(1_000_000), 30, signer(999));
        assert_eq!(full.excluded_len(), EXCLUDED_CAP, "the cap holds");
        assert!(full.was_excluded(&id(1_000_000)), "the newcomer is remembered");
    }

    /// **About 130 seated keys spending one burst each do not shut an honest
    /// signer out.** First-come, 130 × 64 filled the queue and every honest
    /// `/tx` answered `queued: false` on every node; past the high-water mark
    /// each signer holds its share, and the queue keeps room.
    ///
    /// Mutation that bites: drop the high-water refusal in `push_as`; the
    /// flood fills the queue to its cap.
    #[test]
    fn many_signers_filling_the_pool_leave_room_for_an_honest_one() {
        let mut mp = Mempool::default();
        let mut n = 0u64;
        for key in 0..130 {
            for _ in 0..64 {
                mp.push_as(tx(n), signer(key));
                n += 1;
            }
        }
        assert!(mp.len() < MAX_QUEUE_LEN, "the flood holds the queue below its cap: {}", mp.len());
        for key in 0..130 {
            assert!(mp.held_by(&signer(key)) <= 64, "nobody outgrew one burst");
        }
        assert!(mp.push_as(tx(n), signer(1_000)), "an honest signer with nothing queued is queued");
    }

    /// **One signer cannot hold the queue below its high-water mark either.**
    /// A member refilling its bucket held every entry up to the high-water
    /// mark alone; it holds two blocks of entries, and the next signer is
    /// queued at once.
    ///
    /// Mutation that bites: drop `held >= MAX_PER_SIGNER` from `push_as`; the
    /// one signer queues all 3,000.
    #[test]
    fn one_signer_holds_its_share_of_a_queue_far_from_full() {
        let mut mp = Mempool::default();
        let queued = (0..3_000u64).filter(|&i| mp.push_as(tx(i), signer(7))).count();
        assert_eq!(queued, MAX_PER_SIGNER, "one signer is held to its share below the high-water mark");
        assert!(mp.len() < HIGH_WATER);
        assert!(mp.push_as(tx(5_000), signer(8)), "and another signer is queued beside it");
    }

    /// **At the cap, the signer that filled the queue yields.** A signer under
    /// its share takes the newest entry of whoever holds most above theirs; a
    /// signer at its share takes nothing.
    ///
    /// Mutation that bites: refuse at the cap without reclaiming; the honest
    /// submission below is refused.
    #[test]
    fn a_full_queue_reclaims_from_the_signer_most_over_its_share() {
        let mut mp = Mempool::default();
        let mut n = 0u64;
        // First-come to the high-water mark: 96 signers at 64.
        for key in 0..96 {
            for _ in 0..64 {
                assert!(mp.push_as(tx(n), signer(key)));
                n += 1;
            }
        }
        assert_eq!(mp.len(), HIGH_WATER);
        // Then 128 more at their share, to the cap.
        for key in 96..224 {
            for i in 0..MAX_PER_SIGNER_WHEN_FULL + 4 {
                assert_eq!(mp.push_as(tx(n), signer(key)), i < MAX_PER_SIGNER_WHEN_FULL, "signer {key}, entry {i}");
                n += 1;
            }
        }
        assert_eq!(mp.len(), MAX_QUEUE_LEN);
        assert!(!mp.push_as(tx(n), signer(100)), "a signer at its share takes nothing from a full queue");
        n += 1;
        assert!(mp.push_as(tx(n), signer(5_000)), "a signer under its share is queued");
        assert_eq!(mp.len(), MAX_QUEUE_LEN, "by reclaiming one entry");
        assert_eq!(mp.held_by(&signer(0)), 63, "the newest of the first signer most over its share");
    }
}
