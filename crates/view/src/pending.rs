//! The pending-signature pool: the wire mechanism behind multi-party
//! transactions.
//!
//! A bilateral contract (a Sale, …) or a threshold action
//! (guardian rotation) needs signatures from more than one member. No
//! client ever holds another member's key, so the initiating device signs
//! what it can and parks the transaction here; the counterparties' devices
//! list what awaits them, review, and add their own signatures. When the
//! distinct required signers reach `min_sigs`, the node assembles the
//! `SignedTx` and submits it through the normal verified ingress.
//!
//! Entries are keyed by the transaction digest (the exact bytes everyone
//! signs), co-signs are gossiped like transactions so a pair split across
//! two nodes converges, and completion is idempotent: every node that
//! reaches the threshold submits, and the mempool dedups by content hash.
//!
//! **What a signature is, and which bytes it signs, is the caller's.** The
//! pool asks a [`Scheme`] for both at every place it checks one — the door's
//! `verified_signer`, `sign`, `decline` and `invited_by` — so the checks stay
//! where they are and one rule is enforced whoever calls. The node passes the
//! envelope digest and Ed25519. A simulation, which holds no keys, passes a
//! scheme under which a signature proves only which session called; what the
//! pool derives from a signature is, there, a property of that binding.

use std::collections::{BTreeMap, BTreeSet};

use edet_state::types::{Key, MemberId, Party};
use edet_state::{State, Tx};
use serde::{Deserialize, Serialize};

use crate::sha256;

/// The signing scheme a pool's caller runs under: the bytes an envelope signs,
/// and whether a signature over some bytes verifies.
pub trait Scheme {
    /// The digest a signer of this envelope signs, or `None` if it does not
    /// encode.
    fn digest(&self, chain_id: &str, tx: &Tx, nonce: &[u8; 16], not_after_epoch: u64) -> Option<[u8; 32]>;

    /// Whether `signature` is `key`'s signature over `message`.
    fn verify(&self, key: &Key, message: &[u8], signature: &[u8]) -> bool;
}

/// A completed entry: the transaction, its envelope fields, and every verified
/// signature in key order. The caller assembles its own envelope from it.
#[derive(Clone, Debug)]
pub struct Completed {
    pub tx: Tx,
    pub nonce: [u8; 16],
    pub not_after_epoch: u64,
    pub signers: Vec<Key>,
    pub signatures: Vec<Vec<u8>>,
}

/// TTL for unsigned proposals, in wall-clock seconds (`Node::propose_time`):
/// a proposal nobody finished co-signing in three months is abandoned.
const PENDING_TTL_SECS: u64 = 90 * 86_400;
/// The most entries parties and invitations may hold. **A corridor's mirror
/// entry is outside it** (`PendingPool::open_corridor`): the node opens it, at
/// most one per corridor in the registry, so no party chooses how many there
/// are and none can fill the pool against the ledger's own work.
const MAX_ENTRIES: usize = 1024;
const MAX_TOMBSTONES: usize = 4096;

/// A signature request as it travels over the wire (client → node → peers).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PendingSignReq {
    pub tx: Tx,
    /// The envelope fields that make this proposal's digest unique and
    /// bound to a validity window, exactly like a directly-submitted
    /// `SignedTx`. Chosen by the INITIATOR and carried by every co-signer's
    /// own request too — a co-signer must reproduce the identical digest to
    /// land in the same pool entry (entries are keyed by digest), so their
    /// client reads these back off the `pending` view rather than choosing
    /// its own.
    pub nonce: [u8; 16],
    pub not_after_epoch: u64,
    /// Parties whose signatures this transaction wants.
    ///
    /// A `Party::Key` here is a counterparty with no account yet — the case
    /// a trade seats. They may co-sign an entry that names them, and may OPEN
    /// one only on a member's invitation (`invite`): the pool's occupancy
    /// bound is per initiator and keys are free, so an initiator has to be
    /// somebody the ledger can count, and an invitation makes the inviting
    /// member that somebody.
    pub required: Vec<Party>,
    /// How many distinct members of `required` must sign (threshold
    /// actions like guardian rotation need fewer than all). **A slot naming a
    /// key must always sign** (`complete`), whatever the count: the key of a
    /// rotation is counted in `min_sigs` beside the guardians' threshold.
    pub min_sigs: usize,
    pub signer: Key,
    pub signature: Vec<u8>,
    /// A member's standing invitation to be bought from, carried by a key
    /// with no account that opens its own first purchase. Absent on every
    /// other request.
    #[serde(default)]
    pub invite: Option<Invite>,
}

/// **A member's invitation to be bought from**, the thing that pays for a
/// pool entry a key opens.
///
/// A key cannot be charged for occupancy, so an entry it opens is charged
/// to the member it names — and only with that member's signature over
/// this, or anybody who knew a member id could keep that member's inbox
/// full of junk from fresh keys. The seller's wallet mints one when it shows
/// its "pay me" QR and the buyer's wallet carries it back with the purchase.
/// It is bounded three ways: it expires (`not_after_secs`), what it opens is
/// spent from the inviter's own rate bucket, and an inviter holds at most
/// `MAX_INVITED_PER_MEMBER` such entries at once. A captured invitation
/// therefore buys a few junk requests into ONE member's inbox until it
/// expires, each visible and declinable, and nothing global.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Invite {
    /// The inviting member's key: the party whose bucket and inbox this
    /// entry is charged to.
    pub key: Key,
    /// Wall-clock seconds after which the invitation is void.
    pub not_after_secs: u64,
    pub nonce: [u8; 16],
    /// The inviter's signature over `invite_message`, under the caller's
    /// [`Scheme`] — Ed25519 on a node.
    pub signature: Vec<u8>,
}

/// How many entries opened on one member's invitations may be open at once.
pub const MAX_INVITED_PER_MEMBER: usize = 8;

/// The pool's refusals of an opening, one string each wherever it is refused.
const ALREADY_CLOSED: &str = "already completed or declined";
const ALREADY_SIGNED: &str = "already signed";
const TOO_MANY_INVITED: &str = "too many open invitations for this member";
const POOL_FULL: &str = "pending pool full";

/// The tag an invitation's message opens with.
pub const INVITE_DOMAIN: &str = "edet-invite-v1";

/// The marker a decline signs behind the proposal's digest (`decline_message`):
/// the one tag that follows its data instead of leading it.
pub const DECLINE_DOMAIN: &[u8] = b"edet-decline";

/// The bytes an invitation signs: a domain tag, the chain it is for, the
/// inviting key, the expiry and the nonce, newline-separated, exactly like
/// the viewer credential's message.
///
/// Mirrored client-side by `ui/wallet/src/lib/invite.ts::inviteMessage`; both are
/// pinned against the same fixed vector (the Rust test in this module and
/// `ui/wallet/src/lib/__tests__/invite.test.ts`), so a change on either side
/// breaks a test on that side.
pub fn invite_message(chain_id: &str, key: &Key, not_after_secs: u64, nonce: &[u8; 16]) -> Vec<u8> {
    let key_hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
    let nonce_hex: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
    format!("{INVITE_DOMAIN}\n{chain_id}\n{key_hex}\n{not_after_secs}\n{nonce_hex}").into_bytes()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PendingDeclineReq {
    /// Hex digest of the transaction being declined.
    pub digest: String,
    pub signer: Key,
    pub signature: Vec<u8>,
}

/// **Who made an entry**, beyond the party that signed it.
///
/// An entry is opened by a party's signature, in person or on an invitation
/// (`PendingPool::sign`), or by the node itself for a corridor: the mirror of
/// a partner's send is a purchase by the corridor row, which signs nothing,
/// so the entry names the beneficiary as the one party whose signature is
/// wanted, and the node opened it on the partner's evidence
/// (`PendingPool::open_corridor`).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Origin {
    /// A party opened it, by signing.
    #[default]
    Party,
    /// The node opened it, for the corridor to `partner`, to mirror the
    /// partner's send number `n` of `amount_minor` in the partner's minor
    /// units, as its attested body says. At most one per number, and at most a
    /// window of them per corridor (`k::CORRIDOR_WINDOW`): a newer one for the
    /// same number replaces it.
    Corridor { partner: String, n: u64, amount_minor: u64 },
}

#[derive(Clone, Debug)]
pub struct PendingEntry {
    /// Who made the entry (`Origin`).
    pub origin: Origin,
    pub tx: Tx,
    pub nonce: [u8; 16],
    pub not_after_epoch: u64,
    pub required: Vec<Party>,
    pub min_sigs: usize,
    /// The member whose occupancy this entry counts against: whoever opened
    /// it, or the inviter when a key did.
    pub initiator: MemberId,
    /// Who actually opened it — a member, or the invited key. What an inbox
    /// shows as "from".
    pub opener: Party,
    pub created_secs: u64,
    /// Verified signatures collected so far (key → signature bytes).
    pub sigs: BTreeMap<Key, Vec<u8>>,
}

/// How many entries one initiator may hold while the pool is full.
///
/// The cap is a FAIR SHARE, not a per-member quota: it binds only once the
/// pool is at `MAX_ENTRIES`, so ordinary use is unaffected and a member with
/// genuinely many proposals in flight is never throttled by a pool that has
/// room. Without it, occupancy was first-come: one member opening
/// `MAX_ENTRIES` self-signed proposals that never complete and never age out
/// (the TTL is 90 days) locked every other member out of multi-party
/// transactions network-wide, since the pool's state is gossiped.
const MAX_ENTRIES_PER_INITIATOR_WHEN_FULL: usize = 16;

#[derive(Clone, Default)]
pub struct PendingPool {
    entries: BTreeMap<[u8; 32], PendingEntry>,
    /// Digests that completed or were declined — refuse resurrection by
    /// late gossip.
    ///
    /// Insertion-ordered alongside the set, so the bound evicts the OLDEST
    /// rather than forgetting everything. A `clear()` on overflow meant a
    /// flood of `MAX_TOMBSTONES + 1` throwaway proposals erased the record of
    /// a victim's decline — and their captured co-signature, which the pool
    /// gossips network-wide by design, could then be replayed to assemble the
    /// very transaction they had refused. Its signatures are genuine over
    /// those bytes, so the verified ingress accepts it.
    tombstones: BTreeSet<[u8; 32]>,
    tombstone_order: std::collections::VecDeque<[u8; 32]>,
}

/// Message a decliner signs: bound to the digest but distinct from the
/// transaction's own signing payload, so a decline can never double as a
/// co-sign (or vice versa).
///
/// Mirrored client-side by `ui/wallet/src/lib/submit.ts::declineMessage`; the two
/// MUST agree byte-for-byte or a decline signed in the app fails to verify
/// here. Both are pinned against the same fixed vector — the Rust test in
/// this module and the vitest `ui/wallet/src/lib/__tests__/decline-message.test.ts`
/// — so a change to the marker bytes breaks a test on whichever side changed.
pub fn decline_message(digest: &[u8; 32]) -> [u8; 32] {
    let mut bytes = Vec::with_capacity(32 + 12);
    bytes.extend_from_slice(digest);
    bytes.extend_from_slice(DECLINE_DOMAIN);
    sha256(&bytes)
}

/// **Does this request carry a valid invitation, and from whom?** `Some` names
/// the inviting member and the key that signed the invitation — the key the
/// door charges.
///
/// **The invitation names its inviter by any key that names the account**
/// (`State::member_of_key`): a key it signs with, or one a guardian rotation
/// retired, which is how a pay code minted before the rotation, naming the
/// account's origin key, still names it. **It is signed by a key the inviter
/// signs with now** (`Member::has_key`): the named key where that is current,
/// else one of the inviter's current keys, so an invitation signed by a
/// retired key alone is void, since a retired key signs nothing
/// ([`invite_signers`] says which keys are asked).
///
/// An invitation is to BUY from the inviter and nothing else: the opening key
/// must be the debtor, the inviter the creditor, the two of them the whole
/// required set. A junk transaction would still be bounded by the cap, but
/// the inviter's inbox is for purchases, so the door refuses anything else.
/// Called at the door (for the bucket) and in `sign` (for the room), so there
/// is one rule.
pub fn invited_by(scheme: &dyn Scheme, state: &State, req: &PendingSignReq, now_secs: u64) -> Option<(MemberId, Key)> {
    let inv = req.invite.as_ref()?;
    if inv.not_after_secs < now_secs {
        return None;
    }
    let inviter = state.member_of_key(&inv.key)?;
    let message = invite_message(&state.chain_id, &inv.key, inv.not_after_secs, &inv.nonce);
    let signer = invite_signers(state, &inv.key)
        .into_iter()
        .find(|k| scheme.verify(k, &message, &inv.signature))?;
    let buyer = Party::Key(req.signer);
    let names_inviter = |p: &Party| fills(state, p, &Party::Member(inviter));
    let purchase = match &req.tx {
        // The invited party has no account, so no sale naming it can be a
        // repayment (`sale::repays`), which nets between two.
        Tx::Sale { seller, buyer: b, .. } => *b == buyer && names_inviter(seller),
        _ => false,
    };
    if !purchase {
        return None;
    }
    if req.required.len() != 2
        || req.min_sigs != 2
        || !req.required.contains(&buyer)
        || !req.required.iter().any(names_inviter)
    {
        return None;
    }
    Some((inviter, signer))
}

/// **The keys an invitation naming `named` may be signed by**: `named` itself
/// where its account signs with it, else every key that account signs with
/// now (at most `MAX_KEYS_PER_ACCOUNT`); none where it names no account.
/// What the caller verifies, and what [`invited_by`] asks its scheme.
pub fn invite_signers(state: &State, named: &Key) -> Vec<Key> {
    let Some(m) = state.member_of_key(named).and_then(|id| state.members.get(&id)) else {
        return Vec::new();
    };
    if m.has_key(named) {
        vec![*named]
    } else {
        m.keys.clone()
    }
}

/// The member a party names: itself where it is a member of the ledger, and
/// the account a key names, by a key it signs with or one a rotation
/// retired.
fn named_member(state: &State, party: &Party) -> Option<MemberId> {
    match party {
        Party::Member(id) => state.members.contains_key(id).then_some(*id),
        Party::Key(k) => state.member_of_key(k),
    }
}

/// **Whether `party` fills the slot `slot` names**: the same party, or the
/// same account however each names it. A slot naming a member by a key it
/// holds or held (its origin key on a pay code, retired by a rotation) is
/// filled by that member signing with a key it holds now; a key no account
/// holds fills only a slot naming that very key.
pub fn fills(state: &State, slot: &Party, party: &Party) -> bool {
    slot == party || named_member(state, slot).is_some_and(|a| named_member(state, party) == Some(a))
}

/// Whether `party` fills any slot of `required`.
fn wanted(state: &State, required: &[Party], party: &Party) -> bool {
    required.iter().any(|slot| fills(state, slot, party))
}

/// The party whose verified signature this request carries, if any.
///
/// Split out so the ingress can establish "this really signed these bytes"
/// BEFORE the request is allowed to occupy a rate-limiter slot — the limiter
/// keys on `signer`, and a key that costs nothing to mint must not be able to
/// claim a bucket. `PendingPool::sign` calls the same function, so there is one
/// rule rather than a cheap check at the door and a real one inside.
///
/// A key that resolves to no member is a `Party::Key` rather than a refusal,
/// because a newcomer signs their own first trade before they have
/// an account. That does NOT weaken the bucket argument, and the door is where
/// the difference is enforced: `PendingPool::awaits` admits such a signer only
/// against an entry a member already opened naming that exact key, so the
/// buckets a stranger can claim are bounded by entries somebody with standing
/// paid the occupancy for.
pub fn verified_signer(scheme: &dyn Scheme, state: &State, req: &PendingSignReq, digest: &[u8; 32]) -> Option<Party> {
    if !scheme.verify(&req.signer, digest, &req.signature) {
        return None;
    }
    signer_of(state, &req.signer)
}

/// **The party a key signs as**: the member that signs with it, or the key
/// itself where no row holds it. `None` for a key a guardian rotation retired
/// (`Member.retired_keys`): it still names its account, so it is no
/// stranger's key, and it signs nothing, so it is no member's signer.
pub fn signer_of(state: &State, key: &Key) -> Option<Party> {
    match state.member_of_key(key) {
        Some(id) => state
            .members
            .get(&id)
            .is_some_and(|m| m.has_key(key))
            .then_some(Party::Member(id)),
        None => Some(Party::Key(*key)),
    }
}

/// The digest a co-sign request refers to, or `None` if it does not encode.
pub fn request_digest(scheme: &dyn Scheme, state: &State, req: &PendingSignReq) -> Option<[u8; 32]> {
    scheme.digest(&state.chain_id, &req.tx, &req.nonce, req.not_after_epoch)
}

/// Which required parties have a verified signature on the entry.
fn signed_parties(state: &State, entry: &PendingEntry) -> BTreeSet<Party> {
    // A signature by a key retired since it was recorded counts for nobody.
    entry
        .sigs
        .keys()
        .filter_map(|k| signer_of(state, k))
        .filter(|p| wanted(state, &entry.required, p))
        .collect()
}

/// **Whether the entry has what it needs**: `min_sigs` of its required parties
/// have signed, AND every slot that names a KEY has been filled. A slot naming
/// a key is somebody whose signature the transaction cannot do without: the
/// newcomer a first trade seats, or the device a rotation moves an account
/// onto (`ET-ROT-008`), a signature that no threshold of the others stands in
/// for. Counting the parties alone, a rotation asking two of three guardians
/// and the new key would complete on the three guardians, name a key that did
/// not sign, and be refused at the ingress with its entry closed.
fn complete(state: &State, entry: &PendingEntry) -> bool {
    let signed = signed_parties(state, entry);
    signed.len() >= entry.min_sigs
        && entry
            .required
            .iter()
            .all(|slot| matches!(slot, Party::Member(_)) || signed.iter().any(|p| fills(state, slot, p)))
}

pub enum SignOutcome {
    /// Signature recorded; `new` says whether it changed the entry (drives
    /// gossip, exactly like mempool acceptance does for transactions).
    Recorded {
        new: bool,
    },
    /// Threshold reached: the transaction and its signatures, for the caller
    /// to assemble into its envelope and submit. The entry is tombstoned.
    ///
    /// Boxed because a `Tx` names its trade parties by `Party`,
    /// and a party carries a 32-byte key — so the assembled envelope dwarfs
    /// every other variant here, and every `Recorded` would pay for it.
    Complete(Box<Completed>),
    Rejected(&'static str),
}

/// (digest, entry) pairs for a member's pending proposals, borrowed from the
/// pool. Named to keep `for_member`'s return type readable.
pub type PendingList<'a> = Vec<([u8; 32], &'a PendingEntry)>;

impl PendingPool {
    /// Insert or co-sign a proposal. Every signature is verified against
    /// the transaction digest and mapped to a required member before it
    /// counts.
    pub fn sign(&mut self, scheme: &dyn Scheme, state: &State, req: PendingSignReq, now_secs: u64) -> SignOutcome {
        self.prune(now_secs);
        let Some(digest) = request_digest(scheme, state, &req) else {
            return SignOutcome::Rejected("undigestable transaction");
        };
        if self.tombstones.contains(&digest) {
            return SignOutcome::Rejected(ALREADY_CLOSED);
        }
        if req.required.is_empty() || req.min_sigs == 0 || req.min_sigs > req.required.len() {
            return SignOutcome::Rejected("bad signer requirements");
        }
        let Some(party) = verified_signer(scheme, state, &req, &digest) else {
            return SignOutcome::Rejected("bad signature or unknown signer key");
        };
        if !wanted(state, &req.required, &party) {
            return SignOutcome::Rejected("signer is not a required party");
        }
        // Only a member may OPEN an entry, in person or by invitation. A key
        // with no account can co-sign one that names it — the newcomer
        // signing a first trade a member recorded — and can open its own
        // first purchase on a member's invitation, which charges that member:
        // occupancy is accounted per initiator, keys are free, so an initiator
        // has to be somebody the ledger can count.
        let (member, opener) = match (party, self.entries.contains_key(&digest)) {
            (Party::Member(id), _) => (id, Party::Member(id)),
            (Party::Key(_), true) => (self.entries[&digest].initiator, self.entries[&digest].opener),
            (Party::Key(k), false) => match invited_by(scheme, state, &req, now_secs) {
                Some((inviter, _)) => {
                    if self.invited_open(inviter) >= MAX_INVITED_PER_MEMBER {
                        return SignOutcome::Rejected(TOO_MANY_INVITED);
                    }
                    (inviter, Party::Key(k))
                }
                None => {
                    return SignOutcome::Rejected(
                        "only a member, or a key holding a member's invitation, may open a proposal",
                    )
                }
            },
        };
        if self.full_refuses(&digest, member) {
            return SignOutcome::Rejected(POOL_FULL);
        }
        if self.counted() >= MAX_ENTRIES && !self.entries.contains_key(&digest) {
            // Full, and this initiator is within its fair share: reclaim from
            // whoever is over theirs, so the member who filled the pool is the
            // one who yields rather than everybody else.
            for d in self.hogs() {
                self.entries.remove(&d);
            }
        }
        let entry = self.entries.entry(digest).or_insert_with(|| PendingEntry {
            origin: Origin::Party,
            tx: req.tx.clone(),
            nonce: req.nonce,
            not_after_epoch: req.not_after_epoch,
            required: req.required.clone(),
            min_sigs: req.min_sigs,
            initiator: member,
            opener,
            created_secs: now_secs,
            sigs: BTreeMap::new(),
        });
        let new = entry.sigs.insert(req.signer, req.signature).is_none();

        if complete(state, entry) {
            let entry = self.entries.remove(&digest).expect("entry present");
            self.tombstone(digest);
            let (signers, signatures): (Vec<Key>, Vec<Vec<u8>>) = entry.sigs.into_iter().unzip();
            return SignOutcome::Complete(Box::new(Completed {
                tx: entry.tx,
                nonce: entry.nonce,
                not_after_epoch: entry.not_after_epoch,
                signers,
                signatures,
            }));
        }
        SignOutcome::Recorded { new }
    }

    /// **The node opens the entry that asks a beneficiary to sign the mirror
    /// of a partner's send**, charged to nobody's bucket.
    ///
    /// The corridor row is the entry's initiator and its opener, and the
    /// beneficiary the one required party: a key with no row may sign it
    /// (`awaits`), because the entry exists and names that exact key, which is
    /// the same door a newcomer's first trade comes through. Bounded by
    /// construction: **one entry per corridor**, replaced and never
    /// multiplied — a newer entry for the same partner removes the older one,
    /// whatever number it was for — so the pool holds at most as many as the
    /// ledger has corridors, and no party chooses how many. Idempotent for
    /// the same envelope: the digest is the key.
    ///
    /// **Its room is its own**: a corridor's entries are outside `MAX_ENTRIES`
    /// and count against no initiator's share, so a pool full of parties'
    /// proposals cannot keep the ledger's own mirrors from being offered, and
    /// the room is asked before the entry the number holds is dropped. What
    /// bounds them is the window: one entry per number of the partner's line
    /// the ledger has not handled, at most `k::CORRIDOR_WINDOW` per corridor,
    /// refused past it.
    ///
    /// `amount_minor` is the partner's amount, in the partner's minor units,
    /// which the inbox prices at the corridor's rate (`disclose::pending_for`).
    ///
    /// `Err` names why the pool declined: the envelope was completed or
    /// declined already (its digest is tombstoned), or the corridor is not
    /// one the ledger holds open.
    #[allow(clippy::too_many_arguments)]
    pub fn open_corridor(
        &mut self,
        scheme: &dyn Scheme,
        state: &State,
        row: MemberId,
        partner: &str,
        n: u64,
        amount_minor: u64,
        tx: Tx,
        nonce: [u8; 16],
        not_after_epoch: u64,
        seller: Party,
        now_secs: u64,
    ) -> Result<[u8; 32], &'static str> {
        self.prune(now_secs);
        let Some(digest) = scheme.digest(&state.chain_id, &tx, &nonce, not_after_epoch) else {
            return Err("undigestable transaction");
        };
        if self.entries.contains_key(&digest) {
            return Ok(digest);
        }
        if self.tombstones.contains(&digest) {
            return Err(ALREADY_CLOSED);
        }
        // **Room is asked before anything is dropped**, so a refusal never
        // costs the corridor an entry it holds: a corridor entry is outside
        // `MAX_ENTRIES`, and what bounds them is the window, one per number
        // the ledger has not handled. The one this number holds goes only now,
        // when the new one is certain to come.
        if !state
            .corridors
            .get(partner)
            .is_some_and(|c| c.status == edet_state::types::CorridorStatus::Open)
        {
            return Err("no open corridor to that partner");
        }
        let held = self
            .entries
            .values()
            .filter(|e| matches!(&e.origin, Origin::Corridor { partner: p, n: m, .. } if p == partner && *m != n))
            .count();
        if held >= edet_kernel::constants::CORRIDOR_WINDOW as usize {
            return Err("the corridor holds a window of entries already");
        }
        self.entries
            .retain(|_, e| !matches!(&e.origin, Origin::Corridor { partner: p, n: m, .. } if p == partner && *m == n));
        self.entries.insert(
            digest,
            PendingEntry {
                origin: Origin::Corridor { partner: partner.to_string(), n, amount_minor },
                tx,
                nonce,
                not_after_epoch,
                required: vec![seller],
                min_sigs: 1,
                initiator: row,
                opener: Party::Member(row),
                created_secs: now_secs,
                sigs: BTreeMap::new(),
            },
        );
        Ok(digest)
    }

    /// **The entries the node holds for the corridor to `partner`**, by the
    /// partner's send number each mirrors: the digest and the entry.
    pub fn corridor_entries(&self, partner: &str) -> BTreeMap<u64, ([u8; 32], &PendingEntry)> {
        self.entries
            .iter()
            .filter_map(|(d, e)| match &e.origin {
                Origin::Corridor { partner: p, n, .. } if p == partner => Some((*n, (*d, e))),
                _ => None,
            })
            .collect()
    }

    /// The entry the node holds for the partner's send number `n` on the
    /// corridor to `partner`: its digest and the entry.
    pub fn corridor_entry(&self, partner: &str, n: u64) -> Option<([u8; 32], &PendingEntry)> {
        self.entries.iter().find_map(|(d, e)| match &e.origin {
            Origin::Corridor { partner: p, n: m, .. } if p == partner && *m == n => Some((*d, e)),
            _ => None,
        })
    }

    /// Drop the entry the node holds for the partner's send number `n` on the
    /// corridor to `partner`, because the ledger has handled it or offers it
    /// another way. Nobody's decline, so nothing is tombstoned: the envelope
    /// can no longer apply, or is replaced.
    pub fn drop_corridor_number(&mut self, partner: &str, n: u64) -> bool {
        let before = self.entries.len();
        self.entries
            .retain(|_, e| !matches!(&e.origin, Origin::Corridor { partner: p, n: m, .. } if p == partner && *m == n));
        self.entries.len() != before
    }

    /// Drop every entry the node holds for the corridor to `partner`, because
    /// the corridor is closed. Nobody's decline, so nothing is tombstoned.
    pub fn drop_corridor(&mut self, partner: &str) -> bool {
        let before = self.entries.len();
        self.entries
            .retain(|_, e| !matches!(&e.origin, Origin::Corridor { partner: p, .. } if p == partner));
        self.entries.len() != before
    }

    /// Decline (any required party or the initiator): removes the proposal
    /// and tombstones it against re-gossip. Returns whether anything changed.
    pub fn decline(
        &mut self,
        scheme: &dyn Scheme,
        state: &State,
        digest: [u8; 32],
        signer: &Key,
        signature: &[u8],
    ) -> bool {
        if !scheme.verify(signer, &decline_message(&digest), signature) {
            return false;
        }
        let Some(entry) = self.entries.get(&digest) else { return false };
        let Some(party) = signer_of(state, signer) else { return false };
        // A newcomer named by key may refuse a trade they were offered, which
        // is the same right every other required party has.
        if !wanted(state, &entry.required, &party) && Party::Member(entry.initiator) != party {
            return false;
        }
        self.entries.remove(&digest);
        self.tombstone(digest);
        true
    }

    /// Proposals involving `party`: those still awaiting their signature, and
    /// those they signed or initiated that wait on others.
    ///
    /// Keyed by party rather than by member id, so a device whose
    /// key has no account yet can still see the first trade it was offered.
    /// Without that the newcomer would be invisible to the one mechanism that
    /// collects a second signature, and their first trade could only ever be
    /// assembled on one device.
    /// How many entries are still inside their window at `epoch`. An entry
    /// past it is not waiting for anybody: the ledger answers its signature
    /// with `ET-TX-002`, and a count that carried it would say more was
    /// waiting than could ever go through.
    pub fn live_count(&self, epoch: u64) -> usize {
        self.entries.values().filter(|e| e.not_after_epoch >= epoch).count()
    }

    /// How many entries the pool holds, whatever their window, a corridor's
    /// among them (`MAX_ENTRIES` counts a party's): what the metrics page
    /// says it holds.
    pub fn held(&self) -> usize {
        self.entries.len()
    }

    pub fn for_party(&self, state: &State, party: Party) -> (PendingList<'_>, PendingList<'_>) {
        let mut awaiting = Vec::new();
        let mut mine = Vec::new();
        for (digest, entry) in &self.entries {
            let signed = signed_parties(state, entry);
            if wanted(state, &entry.required, &party) && !signed.contains(&party) {
                awaiting.push((*digest, entry));
            } else if signed.contains(&party) || Party::Member(entry.initiator) == party {
                mine.push((*digest, entry));
            }
        }
        (awaiting, mine)
    }

    /// Is an entry that ALREADY EXISTS waiting on this party? The door's check
    /// for a signer with no account (see `verified_signer`).
    pub fn awaits(&self, digest: &[u8; 32], party: &Party) -> bool {
        self.entries.get(digest).is_some_and(|e| e.required.contains(party))
    }

    /// Whether the entry at `digest` holds `key`'s signature — verified over
    /// that digest when it was recorded, so it is the key's consent to exactly
    /// that envelope.
    pub fn holds_signature(&self, digest: &[u8; 32], key: &Key) -> bool {
        self.entries.get(digest).is_some_and(|e| e.sigs.contains_key(key))
    }

    /// **Why `digest` takes no signature at all**: it is closed (completed or
    /// declined). Asked at the door BEFORE any rate bucket is charged, as the
    /// mempool asks `contains` before a token: the refusal `sign` would give
    /// is given for nothing.
    pub fn closed(&mut self, digest: &[u8; 32], now_secs: u64) -> Option<&'static str> {
        self.prune(now_secs);
        self.tombstones.contains(digest).then_some(ALREADY_CLOSED)
    }

    /// **Why the pool would refuse a key opening `digest` on `inviter`'s
    /// invitation now**, if it would — asked at the door BEFORE the inviter's
    /// rate bucket is charged.
    ///
    /// The bucket an invited opening spends is the INVITER's (a key cannot be
    /// charged for occupancy), and the inviter's own co-signatures spend the
    /// same one. Charged ahead of a refusal, a captured "pay me" QR drains it
    /// for free: every request past `MAX_INVITED_PER_MEMBER` is refused by the
    /// cap inside `sign` after it has taken a token, and whoever holds the
    /// invitation keeps the merchant rate-limited out of their own pending
    /// pool. The refusals `sign` would make of an opening are answered here
    /// instead, from the same helpers, so a refused request costs the inviter
    /// nothing and one rule is enforced at both places.
    /// An opening whose signature the pool already holds is one of them.
    pub fn refuses_invited_open(
        &mut self,
        digest: &[u8; 32],
        signer: &Key,
        inviter: MemberId,
        now_secs: u64,
    ) -> Option<&'static str> {
        self.prune(now_secs);
        if self.tombstones.contains(digest) {
            return Some(ALREADY_CLOSED);
        }
        if self.holds_signature(digest, signer) {
            return Some(ALREADY_SIGNED);
        }
        if self.entries.contains_key(digest) {
            return None;
        }
        if self.invited_open(inviter) >= MAX_INVITED_PER_MEMBER {
            return Some(TOO_MANY_INVITED);
        }
        if self.full_refuses(digest, inviter) {
            return Some(POOL_FULL);
        }
        None
    }

    /// How many entries keys opened on `inviter`'s invitations stand open.
    fn invited_open(&self, inviter: MemberId) -> usize {
        self.entries
            .values()
            .filter(|e| e.initiator == inviter && matches!(e.opener, Party::Key(_)))
            .count()
    }

    /// The entries `MAX_ENTRIES` counts: every one a party or an invitation
    /// opened. A corridor's entry is the node's, one per corridor, and counts
    /// against nobody.
    fn counted(&self) -> usize {
        self.entries.values().filter(|e| e.origin == Origin::Party).count()
    }

    /// Whether a full pool refuses `member` a NEW entry at `digest`: they hold
    /// their fair share already, or nobody holds more than theirs to reclaim.
    fn full_refuses(&self, digest: &[u8; 32], member: MemberId) -> bool {
        if self.counted() < MAX_ENTRIES || self.entries.contains_key(digest) {
            return false;
        }
        let held = self
            .entries
            .values()
            .filter(|e| e.origin == Origin::Party && e.initiator == member)
            .count();
        held >= MAX_ENTRIES_PER_INITIATOR_WHEN_FULL || self.hogs().is_empty()
    }

    /// The entries a full pool reclaims: one from each initiator over their
    /// fair share, the one with the latest `created_secs`.
    fn hogs(&self) -> Vec<[u8; 32]> {
        let mut by_initiator: BTreeMap<MemberId, Vec<([u8; 32], u64)>> = BTreeMap::new();
        for (d, e) in self.entries.iter().filter(|(_, e)| e.origin == Origin::Party) {
            by_initiator.entry(e.initiator).or_default().push((*d, e.created_secs));
        }
        by_initiator
            .into_values()
            .filter(|v| v.len() > MAX_ENTRIES_PER_INITIATOR_WHEN_FULL)
            .flat_map(|mut v| {
                v.sort_by_key(|&(d, created)| (std::cmp::Reverse(created), d));
                v.into_iter().take(1).map(|(d, _)| d).collect::<Vec<_>>()
            })
            .collect()
    }

    pub fn signed_parties_of(&self, state: &State, entry: &PendingEntry) -> Vec<Party> {
        signed_parties(state, entry).into_iter().collect()
    }

    fn prune(&mut self, now_secs: u64) {
        self.entries
            .retain(|_, e| e.created_secs.saturating_add(PENDING_TTL_SECS) > now_secs);
        while self.tombstone_order.len() > MAX_TOMBSTONES {
            if let Some(oldest) = self.tombstone_order.pop_front() {
                self.tombstones.remove(&oldest);
            }
        }
    }

    fn tombstone(&mut self, digest: [u8; 32]) {
        if self.tombstones.insert(digest) {
            self.tombstone_order.push_back(digest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hex32;

    /// A scheme under which the digest is the hash of the nonce: distinct per
    /// nonce, and nothing is ever signed.
    struct ByNonce;

    impl Scheme for ByNonce {
        fn digest(&self, _: &str, _: &Tx, nonce: &[u8; 16], _: u64) -> Option<[u8; 32]> {
            Some(sha256(nonce))
        }
        fn verify(&self, _: &Key, _: &[u8], _: &[u8]) -> bool {
            false
        }
    }

    fn corridor_world() -> (State, MemberId) {
        use edet_state::types::{Corridor, CorridorStatus};
        let mut st = State::default();
        let row = st.new_account(Vec::new());
        st.corridors.insert(
            "edet-peer".into(),
            Corridor {
                row,
                status: CorridorStatus::Open,
                partner_set: vec![([1u8; 32], 1)],
                partner_height: 0,
                recorded_epoch: 0,
                rate_ppb: edet_state::corridor::RATE_ONE_PPB,
                partner_unit: 100,
                unit_height: 0,
                rate_cooldown_until: 0,
                next_send: 0,
                forwarding: false,
                in_flight: BTreeMap::new(),
                waiting: BTreeMap::new(),
                next_mirror: 0,
                refused: Default::default(),
                entered: vec![(0, 0)],
                handled: BTreeMap::new(),
                mirrored: Vec::new(),
                forwards: BTreeMap::new(),
            },
        );
        (st, row)
    }

    fn mirror_tx(n: u64) -> Tx {
        Tx::CorridorForward {
            partner: "edet-peer".into(),
            n,
            evidence: edet_state::types::Evidence {
                path: String::new(),
                body: Vec::new(),
                nonce: [0; 16],
                attestations: Vec::new(),
            },
        }
    }

    /// **A corridor's mirror entries have room outside `MAX_ENTRIES`**, and a
    /// refusal never drops a live entry: a pool full of parties' proposals
    /// still takes the ledger's own, one per number of the partner's line, a
    /// newer one for the same number replacing it and another number added
    /// beside it, at most a window of them per corridor; the digest of a
    /// closed one is refused with the live entries kept; a partner that is no
    /// open corridor is refused.
    #[test]
    fn a_corridor_entry_has_room_outside_the_pool_and_a_refusal_keeps_the_live_one() {
        let (st, row) = corridor_world();
        let mut pool = PendingPool::default();
        // The pool full of proposals parties opened.
        for i in 0..MAX_ENTRIES {
            let mut nonce = [0u8; 16];
            nonce[..8].copy_from_slice(&(1_000 + i as u64).to_le_bytes());
            let digest = sha256(&nonce);
            pool.entries.insert(
                digest,
                PendingEntry {
                    origin: Origin::Party,
                    tx: mirror_tx(0),
                    nonce,
                    not_after_epoch: 100,
                    required: Vec::new(),
                    min_sigs: 1,
                    initiator: i as MemberId + 100,
                    opener: Party::Member(i as MemberId + 100),
                    created_secs: 0,
                    sigs: BTreeMap::new(),
                },
            );
        }
        assert_eq!(pool.entries.len(), MAX_ENTRIES);
        let seller = Party::Key([9u8; 32]);
        let nonce_of = |n: u64, salt: u8| {
            let mut nonce = [salt; 16];
            nonce[..8].copy_from_slice(&n.to_le_bytes());
            nonce
        };
        let open = |pool: &mut PendingPool, n: u64, salt: u8| {
            pool.open_corridor(&ByNonce, &st, row, "edet-peer", n, 100, mirror_tx(n), nonce_of(n, salt), 100, seller, 0)
        };
        let first = open(&mut pool, 1, 0).expect("a full pool still takes the corridor's entry");
        assert_eq!(pool.entries.len(), MAX_ENTRIES + 1);
        // Another number sits beside it: the window, not the corridor, is the
        // unit of occupancy.
        let other = open(&mut pool, 2, 0).expect("another number is added beside it");
        assert_eq!(pool.entries.len(), MAX_ENTRIES + 2, "one per number");
        let held: Vec<(u64, [u8; 32])> = pool
            .corridor_entries("edet-peer")
            .into_iter()
            .map(|(n, (d, _))| (n, d))
            .collect();
        assert_eq!(held, vec![(1, first), (2, other)]);
        // A newer one for the same number replaces it and never multiplies.
        let second = open(&mut pool, 2, 1).expect("a newer one for the number replaces it");
        assert_eq!(pool.entries.len(), MAX_ENTRIES + 2, "one per number, never multiplied");
        assert_eq!(pool.corridor_entry("edet-peer", 2).map(|(d, _)| d), Some(second));
        assert!(!pool.entries.contains_key(&other));
        assert_eq!(pool.corridor_entry("edet-peer", 1).map(|(d, _)| d), Some(first), "the other number stays");

        // A refusal keeps the live entries: this digest was closed (declined or
        // signed) and is not offered again.
        pool.tombstone(sha256(&nonce_of(3, 0)));
        assert_eq!(open(&mut pool, 3, 0), Err(ALREADY_CLOSED));
        assert_eq!(pool.corridor_entries("edet-peer").len(), 2, "the live entries stay");
        // A partner the ledger holds no open corridor to is none of the pool's.
        let refused =
            pool.open_corridor(&ByNonce, &st, row, "edet-nowhere", 1, 100, mirror_tx(1), [7u8; 16], 100, seller, 0);
        assert!(refused.is_err());
        assert_eq!(pool.entries.len(), MAX_ENTRIES + 2);
        assert_eq!(pool.counted(), MAX_ENTRIES, "and the parties' count never held them");

        // **A window of entries per corridor, and no more**: the numbers up
        // to the window fill it, the next is refused with every entry kept,
        // and one dropped (handled) makes room for one.
        let window = edet_kernel::constants::CORRIDOR_WINDOW;
        // Under another nonce salt: number 3's first digest is the tombstoned
        // one, and the parties' nonces above hold the numbers from a thousand.
        for n in 3..window {
            open(&mut pool, n, 1).expect("inside the window");
        }
        assert_eq!(pool.corridor_entries("edet-peer").len(), window as usize - 1);
        open(&mut pool, window, 1).expect("the window's last number");
        assert_eq!(pool.corridor_entries("edet-peer").len(), window as usize);
        assert!(open(&mut pool, window + 1, 1).is_err(), "a window and no more");
        assert_eq!(pool.corridor_entries("edet-peer").len(), window as usize, "nothing was dropped for it");
        assert!(open(&mut pool, 2, 2).is_ok(), "a number already held is replaced, not added");
        assert!(pool.drop_corridor_number("edet-peer", 1), "the ledger handled number 1");
        assert!(!pool.drop_corridor_number("edet-peer", 1));
        open(&mut pool, window + 1, 1).expect("room for one");
        assert!(pool.drop_corridor("edet-peer"), "the corridor closed");
        assert!(pool.corridor_entries("edet-peer").is_empty());
        assert_eq!(pool.entries.len(), MAX_ENTRIES);
    }

    /// A scheme under which a signature is the signer's own key bytes: the
    /// digest is the hash of the nonce and the signature of anybody proves
    /// itself.
    struct SelfSigned;

    impl Scheme for SelfSigned {
        fn digest(&self, _: &str, _: &Tx, nonce: &[u8; 16], _: u64) -> Option<[u8; 32]> {
            Some(sha256(nonce))
        }
        fn verify(&self, key: &Key, _: &[u8], signature: &[u8]) -> bool {
            key.as_slice() == signature
        }
    }

    /// **A slot naming a key signs whatever the threshold.** A rotation asks
    /// two of three guardians and the key it parks: `min_sigs` is the three
    /// parties, and three guardians are three parties. The entry waits for the
    /// new device rather than completing without it, and completes on the
    /// signature that is missing.
    ///
    /// Mutation that bites: complete on `signed_parties(..).len() >= min_sigs`
    /// alone; the third guardian closes the entry without the new key.
    #[test]
    fn an_entry_naming_a_key_waits_for_it_whatever_the_threshold() {
        let mut st = State::default();
        let keys: Vec<Key> = (1..=4u8).map(|n| [n; 32]).collect();
        let ids: Vec<MemberId> = keys.iter().map(|k| st.new_account(vec![*k])).collect();
        let (guardians, new_key) = (&ids[..3], [0xA9u8; 32]);
        let tx = Tx::RotateRequest { member: ids[3], new_keys: vec![new_key] };
        let required: Vec<Party> = guardians
            .iter()
            .map(|&g| Party::Member(g))
            .chain([Party::Key(new_key)])
            .collect();
        let req = |signer: Key| PendingSignReq {
            tx: tx.clone(),
            nonce: [3u8; 16],
            not_after_epoch: 100,
            required: required.clone(),
            min_sigs: 3,
            signer,
            signature: signer.to_vec(),
            invite: None,
        };
        let mut pool = PendingPool::default();
        for g in &keys[..3] {
            let outcome = pool.sign(&SelfSigned, &st, req(*g), 0);
            assert!(matches!(outcome, SignOutcome::Recorded { .. }), "three guardians are not the new key");
        }
        match pool.sign(&SelfSigned, &st, req(new_key), 0) {
            SignOutcome::Complete(done) => {
                assert_eq!(done.signers.len(), 4, "every guardian that signed, and the key");
                assert!(done.signers.contains(&new_key));
            }
            _ => panic!("the new key's signature completes the entry"),
        }

        // The threshold still counts the guardians: two of three and the key.
        let mut pool = PendingPool::default();
        assert!(matches!(pool.sign(&SelfSigned, &st, req(keys[0]), 0), SignOutcome::Recorded { .. }));
        assert!(matches!(pool.sign(&SelfSigned, &st, req(new_key), 0), SignOutcome::Recorded { .. }));
        assert!(matches!(pool.sign(&SelfSigned, &st, req(keys[1]), 0), SignOutcome::Complete(_)));
    }

    use super::{decline_message, invite_message};

    /// Cross-pin with `ui/wallet/src/lib/invite.ts::inviteMessage` and its vitest:
    /// the same fixed inputs must produce these exact bytes on both sides.
    #[test]
    fn invite_message_matches_the_cross_pinned_vector() {
        let msg = invite_message("edet-dev-1", &[0x01; 32], 1_700_000_000, &[0x0a; 16]);
        let hex: String = msg.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "656465742d696e766974652d76310a656465742d6465762d310a303130313031303130313031303130313031303130313031303130313031303130313031303130313031303130313031303130313031303130313031303130310a313730303030303030300a3061306130613061306130613061306130613061306130613061306130613061"
        );
    }

    /// Cross-pin with `ui/wallet/src/lib/submit.ts::declineMessage` and its vitest
    /// (`ui/wallet/src/lib/__tests__/decline-message.test.ts`): both compute
    /// sha256(digest ++ b"edet-decline"). Pinning the SAME fixed vector
    /// (digest = 0x00..0x1f) here means a change to the marker bytes on either
    /// side breaks a test on that same side, not silently only the TS one.
    #[test]
    fn decline_message_matches_the_cross_pinned_vector() {
        let mut digest = [0u8; 32];
        for (i, b) in digest.iter_mut().enumerate() {
            *b = i as u8;
        }
        assert_eq!(
            hex32(&decline_message(&digest)),
            "ad8631756224977aaa36906d859f311af2caea7635032ce909f8db9bf3438a92"
        );
    }
}
