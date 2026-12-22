//! Accounts and keys: looking a member up by key, opening an account, the
//! seed members and consensus keys, and the genesis validator.

use edet_kernel::constants as k;

use crate::types::*;

use super::{State, ADDRESS_DOMAIN};

impl State {
    /// The account a key NAMES: one it signs with, or one a rotation retired,
    /// which still names the account and signs nothing but the buyer's side of
    /// a purchase under a pass (`Member::signs_under_pass`). For an address lookup,
    /// a party named by key and the claim a key lays on a seating. Whoever a
    /// signature is billed to, seated on or stamped for is `member_signing`.
    pub fn member_of_key(&self, key: &Key) -> Option<MemberId> {
        self.key_index.get(key).copied()
    }

    /// The account a key SIGNS for: `member_of_key` where the key is one of
    /// the account's live keys. A key a rotation retired signs for nobody, so
    /// it is billed nothing, seats nothing, stamps nothing and stakes nothing
    /// wherever it rides on an envelope.
    pub fn member_signing(&self, key: &Key) -> Option<MemberId> {
        self.member_of_key(key)
            .filter(|id| self.members.get(id).is_some_and(|m| m.has_key(key)))
    }

    /// Is this key one a rotation retired: it names an account that does not
    /// sign with it?
    pub fn is_retired_key(&self, key: &Key) -> bool {
        self.member_of_key(key).is_some() && self.member_signing(key).is_none()
    }

    /// Insert a founding seed member and their declared seed (the genesis
    /// manifest, §Adoption).
    ///
    /// **The genesis seed is not a default. It is the only seed.** A
    /// community may choose to seed nothing and it will work — every
    /// obligation uncovered, borne bilaterally, which is an ordinary mutual
    /// credit network. What it can never do is leave that state: with no
    /// seed member there is no source arc, so no capacity, so nothing may be
    /// conferred, so no settlement stakes anything, so no member can ever
    /// declare a seed. Zero is absorbing, and the free-signature bound says
    /// no amount of subsequent trading substitutes for the seed.
    ///
    /// Founders are given no stakes in one another. A community begins with
    /// people willing to stand behind it, not with a graph — a founder's own
    /// capacity is what the OTHER seed members have put behind them, which
    /// they earn the same way everyone else does.
    ///
    /// Size the seed to **peak simultaneous** covered credit, never annual
    /// volume: the seed is not consumed, it is reserved, released and reserved
    /// again, so it turns over once per settlement term — 12× a year at the
    /// maturity floor of 30 epochs, which is the fastest any chain admits, and
    /// 4× on 90-day terms (`examples/seed_table.rs`, gated by `just
    /// seed-table-check`). Err low — understating costs friction that the
    /// uncovered tier absorbs, while overstating is the error with no later
    /// correction.
    pub fn add_seed_member(&mut self, keys: Vec<Key>, seed: f64) -> crate::errors::Res<MemberId> {
        use crate::errors::{Error, ET_ADM_DUP_KEY};
        if keys.is_empty()
            || keys
                .iter()
                .any(|k| self.key_index.contains_key(k) || self.members.values().any(|m| m.consensus_key == Some(*k)))
        {
            return Err(Error(ET_ADM_DUP_KEY));
        }
        // A ceremony can mis-type a number, and this is the one door that
        // seats a seed with no signature to check it against: a saturating
        // `1e300` here would be the whole roll, past every later bound.
        if !Self::amount_representable(seed) {
            return Err(Error(crate::errors::ET_CTR_BAD_AMOUNT));
        }
        let id = self.new_account(keys);
        let minor = Self::to_minor(seed);
        if minor > 0 {
            // Genesis seed is EXTERNAL by definition, and this is the one
            // place that can be said without checking anything. The ledger
            // cannot verify externality — that is the free-signature bound
            // (§Security), which is why genesis was a ceremony and not a
            // verification. What it can do is admit seed only where a
            // ceremony seated it, and this is the first of them; §Governance's
            // amendments are the rest, and there is no third door.
            self.seed_members.insert(id, minor);
        }
        Ok(id)
    }

    /// **The address of an account seated on chain `chain_id` with `key`**:
    /// the first 20 bytes of `sha256("edet-addr-v4" ‖ u64be(len chain) ‖
    /// chain ‖ u64be(len key) ‖ key)`. Bound to the chain, so one key seated
    /// on two ledgers is two accounts and nobody can hold another's account
    /// on a ledger it never joined; each part framed by its length, so the
    /// preimage is injective. What a row is given when it is seated
    /// (`Member.address`) and what a key with no row will be given, so a
    /// wallet shows a newcomer its address before the trade that seats it.
    /// The views and the wallet derive it the same way, pinned by one vector.
    pub fn address_of(chain_id: &str, key: &Key) -> [u8; 20] {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(ADDRESS_DOMAIN);
        h.update((chain_id.len() as u64).to_be_bytes());
        h.update(chain_id.as_bytes());
        h.update((key.len() as u64).to_be_bytes());
        h.update(key);
        let digest = h.finalize();
        let mut out = [0u8; 20];
        out.copy_from_slice(&digest[..20]);
        out
    }

    /// Create an account. Not a transition and not an admission: this is the
    /// bookkeeping every path shares, and it grants nothing — a fresh account
    /// has no incident stakes, hence a capacity of zero.
    pub fn new_account(&mut self, keys: Vec<Key>) -> MemberId {
        let id = self.next_member;
        self.next_member += 1;
        for key in &keys {
            self.key_index.insert(*key, id);
        }
        // Fixed here, from the key the row is seated with, and never again.
        let address = keys.first().map(|k| Self::address_of(&self.chain_id, k));
        self.members.insert(
            id,
            Member {
                id,
                keys,
                address,
                retired_keys: Vec::new(),
                consensus_key: None,
                status: MemberStatus::Active,
                joined_epoch: self.epoch,
                guardian: None,
                pending_rotation: None,
                beneficiaries: Default::default(),
                supporters_of: Default::default(),
                rep: Reputation::default(),
                pos: 0,
                pos_parts: Vec::new(),
                debt_out: 0,
                bonds: Default::default(),
                bond_free_used: 0,
                bond_saturated_epochs: 0,
                bond_denied_this_epoch: false,
                // Filled by `apply::seat_pair`, where the reservation that
                // bought the row is taken. A ceremony's own rows carry `None`,
                // and no slot: the slot is what a seat paid for.
                seat: None,
                seat_slot: false,
                drawn: Default::default(),
                legs: Vec::new(),
                relieved: Default::default(),
                levied: 0,
                // A ceremony's row reads as signing now until the block that
                // brings the chain to the wall clock stamps it; a seated row
                // is stamped by the trade that seats it, which it signed.
                last_signed_epoch: 0,
                sold: Sold::default(),
                corridor: None,
                count: Default::default(),
                suspended_at: None,
                exit_at: None,
                empty_since: None,
                last_rotation: None,
            }
            .into(),
        );
        id
    }

    /// Register the key a member's validator signs consensus with (the
    /// genesis manifest's half of `Tx::SetConsensusKey`).
    ///
    /// It is deliberately not a `keys` entry and not in `key_index`: a
    /// consensus key lives on a server and must never be able to sign an
    /// obligation. Refused if the key already belongs to a member or to
    /// another validator.
    pub fn set_consensus_key(&mut self, id: MemberId, key: Key) -> crate::errors::Res<()> {
        use crate::errors::{Error, ET_MEM_UNKNOWN, ET_VAL_KEY_IN_USE};
        if self.key_index.contains_key(&key) || self.members.values().any(|m| m.consensus_key == Some(key)) {
            return Err(Error(ET_VAL_KEY_IN_USE));
        }
        let m = self.members.get_mut(&id).ok_or(Error(ET_MEM_UNKNOWN))?;
        m.consensus_key = Some(key);
        self.claimed.note(key, id);
        Ok(())
    }

    /// **Is this key spoken for**: a member's key (`key_index`, a key a
    /// rotation retired included), a registered consensus key, or a key a
    /// rotation parked while it waits out its veto window. A lookup in the
    /// claimed-keys index where it is fresh (`journal::ClaimedKeys`), each
    /// member it names checked on its own fields; the walk over every member
    /// where it is stale, which answers the same.
    pub fn key_claimed(&self, key: &Key) -> bool {
        if self.key_index.contains_key(key) {
            return true;
        }
        let holds = |m: &Member| crate::journal::claimed_by(m).any(|k| k == *key);
        match self.claimed.holders(key) {
            Some(mut ids) => ids.any(|id| self.members.get(&id).is_some_and(|m| holds(m))),
            None => self.members.values().any(|m| holds(m)),
        }
    }

    /// `key_claimed` by the walk over every member, whatever the index: the
    /// definition the index answers for, for a probe to compare.
    #[doc(hidden)]
    pub fn key_claimed_by_walk(&self, key: &Key) -> bool {
        self.key_index.contains_key(key)
            || self.members.values().any(|m| crate::journal::claimed_by(m).any(|k| k == *key))
    }

    /// Designate a founding validator (genesis manifest). The member must
    /// already exist, be Active, and have registered a consensus key: a
    /// validator whose signing key the ledger cannot name is one no
    /// certificate can be verified against.
    pub fn set_genesis_validator(&mut self, id: MemberId, power: u64) -> crate::errors::Res<()> {
        use crate::errors::{Error, ET_VAL_NOT_ELIGIBLE, ET_VAL_NO_CONSENSUS_KEY, ET_VAL_POWER_TOO_HIGH};
        let eligible = self
            .members
            .get(&id)
            .map(|m| matches!(m.status, MemberStatus::Active))
            .unwrap_or(false);
        if !eligible || power == 0 {
            return Err(Error(ET_VAL_NOT_ELIGIBLE));
        }
        if self.members[&id].consensus_key.is_none() {
            return Err(Error(ET_VAL_NO_CONSENSUS_KEY));
        }
        // The ceiling the `ValidatorPower` vote asks, and the set's total that
        // consensus sums: a genesis past either founds a ledger whose set no
        // node can build (`EdetValidatorSet::build` fails closed).
        let others: u64 = self.validators.iter().filter(|(&v, _)| v != id).map(|(_, &p)| p).sum();
        if power > k::MAX_VALIDATOR_POWER || others.checked_add(power).is_none() {
            return Err(Error(ET_VAL_POWER_TOO_HIGH));
        }
        self.validators.insert(id, power);
        Ok(())
    }
}
