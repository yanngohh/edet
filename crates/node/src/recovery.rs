//! **A chain founded from another's last certified state**: the door off a
//! halt nothing on the chain can repair.
//!
//! A commit needs more than two thirds of the voting power, and so does every
//! change to the set, whose enacting block the old set must commit. A chain
//! whose set lost a third of its power for good therefore commits nothing, a
//! `ValidatorPower` proposal can never enact, and the ledger is frozen with no
//! door on it. The recovery founds a NEW chain id from the last state the old
//! set certified, under a new set. It is an off-chain act, checked by the tool
//! that writes the genesis (`edet-node genesis recover`) and re-checked by
//! every node at boot (`engine_node::genesis_state`), as a founding is.
//!
//! **It copies the certified state and edits nothing in it**: every balance,
//! debt, leg, tally, seed, proposal, stamp, the epoch, the pauses and the
//! replay window. It rewrites four things: the chain id (new, so no signature
//! made for one ledger verifies on the other), the root salt (fresh), the
//! validators (the new set, whole) and the consensus key of each validator the
//! new set names with another key than the one registered
//! (`State::set_consensus_key`, which refuses a key another member holds). A
//! lost validator's key stays registered on its row. The recovered chain
//! starts at height 1 and its ledger epoch goes on: the block that resumes it
//! is a halt like any other (`State::begin_block`), so the days it stood still
//! are recorded in `State::pauses` and nothing stamped in ledger epochs moved
//! across them.
//!
//! **Who may say so is the external seed, as on the chain.** Seed members sign
//! the recovery with their MEMBER keys (`attest::recovery_digest`), and the
//! weight is the live roll at the certified height as the chain counts a vote
//! (`quorum`): more than two thirds, the bar for changing who orders the
//! ledger; once the chain has stood still more than `LEVY_FRANCHISE_TERMS`
//! terms, more than half, so at most one recovery can ever meet it. Both bars
//! are strict, as the chain's are: a tie meets neither. A roll that votes
//! with nothing recovers nothing. **The day is bound to observed time**: the
//! genesis can only say it, and every voter refuses, live, the recovered
//! chain's first block dated before it (`engine_malachite::screen`), so the
//! lowered bar needs the days to have come by the voters' own clocks.
//!
//! **The bundle carries its protocol**, and one written under another protocol
//! than this build's is refused by name (`engine_malachite::certified_state`).
//! A bundle is converted by nothing: a change of the state's shape is crossed
//! by `upgrade` at a halt (`edet_state::shape`), and a chain re-founded from a
//! bundle crosses to a later build that way.

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use edet_kernel::constants as k;
use edet_state::types::{MemberId, MemberStatus};
use edet_state::State;

use crate::attest::RecoveryRequest;
use crate::block::hex32;
use crate::engine_context::EdetValidatorSet;
use crate::engine_malachite::{certified_state, Certified, SnapshotBundle};
use crate::engine_node::{EdetGenesis, EdetGenesisEntry, EdetRecovery, EdetRecoveryAssent};

/// **The state a recovered genesis founds its chain on**, or the first reason
/// it founds nothing, in this order: the chain id, the params a recovered
/// genesis may not name, the salt, the bundle and the state it certifies
/// (`certified_state`), then `recover`.
pub fn recovered_state(genesis: &EdetGenesis, recovery: &EdetRecovery) -> eyre::Result<State> {
    check_chain_id(&genesis.chain_id, &recovery.from_chain_id)?;
    check_params_absent(genesis)?;
    let root_salt = crate::engine_node::root_salt_of(genesis)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(recovery.bundle.as_bytes())
        .map_err(|e| eyre::eyre!("the recovery's bundle is not base64: {e}"))?;
    let bundle = SnapshotBundle::decode(&bytes).map_err(|e| eyre::eyre!("the recovery's bundle: {e}"))?;
    let certified = certified_state(&bundle)?;
    recover(certified, genesis, recovery, root_salt)
}

/// `recovered_state` from the state a bundle certifies: the certified state is
/// the one the genesis names (its chain, height and commitment), the new set
/// resolves to members of it (`resolve_validators`), their consensus keys are
/// registered (`set_consensus_keys`), the set builds, the day is not before
/// the halt (`check_day`), the assents verify (`verify_assents`) and meet the
/// bar (`quorum`); then the chain id and the salt are rewritten and the state
/// is audited whole.
pub fn recover(
    certified: Certified,
    genesis: &EdetGenesis,
    recovery: &EdetRecovery,
    root_salt: [u8; 32],
) -> eyre::Result<State> {
    if certified.state.chain_id != recovery.from_chain_id {
        eyre::bail!(
            "the bundle certifies a state of chain \"{}\", and the recovery names chain \"{}\"",
            certified.state.chain_id,
            recovery.from_chain_id
        );
    }
    if certified.height != recovery.height {
        eyre::bail!(
            "the bundle certifies the state at height {}, and the recovery names height {}",
            certified.height,
            recovery.height
        );
    }
    if certified.app_hash != recovery.app_hash {
        eyre::bail!(
            "the bundle certifies app hash {} at height {}, and the recovery names {}",
            hex32(&certified.app_hash),
            certified.height,
            hex32(&recovery.app_hash)
        );
    }
    let mut state = certified.state;
    let validators = resolve_validators(&state, &genesis.validators).map_err(|e| eyre::eyre!("{e}"))?;
    // What `genesis recover` refuses, asked again of the file: a validator at
    // a third of the power the file does not record as chosen.
    crate::engine_node::check_blocking_power(validators.iter().map(|(&id, &p)| (id, p)), genesis.allow_blocking_power)
        .map_err(|e| eyre::eyre!("{e}"))?;
    set_consensus_keys(&mut state, &genesis.validators, &genesis.chain_id).map_err(|e| eyre::eyre!("{e}"))?;
    state.validators = validators;
    EdetValidatorSet::from_state(&state).map_err(|e| eyre::eyre!("the recovered validator set will not build: {e}"))?;
    check_day(recovery.day, certified.halt_day).map_err(|e| eyre::eyre!("{e}"))?;
    let request = RecoveryRequest {
        from_chain_id: recovery.from_chain_id.clone(),
        height: recovery.height,
        app_hash: recovery.app_hash,
        to_chain_id: genesis.chain_id.clone(),
        fingerprint: set_fingerprint(&genesis.validators),
        set: set_of(&genesis.validators),
        day: recovery.day,
    };
    let assenters = verify_assents(&state, &request, &recovery.assents).map_err(|e| eyre::eyre!("{e}"))?;
    let q = quorum(&state, &assenters, recovery.day, certified.halt_day);
    if !q.met {
        eyre::bail!("{}", q.verdict());
    }
    state.chain_id = genesis.chain_id.clone();
    state.root_salt = root_salt;
    // The commit's audit on a cold cache, as the open runs (`Replica::open`).
    edet_state::invariants::audit_with_cache(&mut state, &mut edet_state::invariants::AuditCache::default())
        .map_err(|v| eyre::eyre!("the recovered state violates invariant {}", v.0))?;
    Ok(state)
}

/// A recovered chain's id: not empty, never the harness prefix, never the old
/// chain's.
pub fn check_chain_id(to: &str, from: &str) -> eyre::Result<()> {
    if to.is_empty() {
        eyre::bail!(
            "a recovered genesis names no chain id: an unset chain id lets a signed transaction or vote replay onto \
             any other network that also left it unset"
        );
    }
    if to.starts_with(crate::block::DEV_CHAIN_ID) {
        eyre::bail!(
            "chain id \"{to}\" begins with the harness prefix \"{}\": a recovered chain is never the harness chain, \
             which boots on published keys and a published salt",
            crate::block::DEV_CHAIN_ID
        );
    }
    if to == from {
        eyre::bail!(
            "the recovered chain's id is the old chain's, \"{to}\": a recovery founds a NEW chain id, or every \
             signature made for the old ledger verifies on the new one"
        );
    }
    Ok(())
}

/// A recovered genesis names no founding seed, floor, visibility or term: the
/// copied state carries all four in its params.
fn check_params_absent(genesis: &EdetGenesis) -> eyre::Result<()> {
    let named: Vec<&str> = [
        ("seed_members", !genesis.seed_members.is_empty()),
        ("min_validators", genesis.min_validators.is_some()),
        ("seal_amounts", genesis.seal_amounts.is_some()),
        ("term", genesis.term.is_some()),
    ]
    .into_iter()
    .filter_map(|(field, present)| present.then_some(field))
    .collect();
    if !named.is_empty() {
        eyre::bail!(
            "a recovered genesis names {}: a recovered chain keeps its params, copied with the state, and its \
             founding seed is the roll the state holds",
            named.join(", ")
        );
    }
    Ok(())
}

/// The new set's fingerprint (`attest::set_fingerprint`) of `set_of`, as
/// `genesis init` prints it and a wallet anchors on, and what every assent
/// signs.
pub fn set_fingerprint(validators: &[EdetGenesisEntry]) -> [u8; 32] {
    crate::attest::set_fingerprint(&set_of(validators))
}

/// **The new set as a request carries it**: every entry with power and a
/// consensus key, its key and its power, sorted by key
/// (`attest::encode_recovery_set`).
pub fn set_of(validators: &[EdetGenesisEntry]) -> Vec<([u8; 32], u64)> {
    let mut set: Vec<([u8; 32], u64)> = validators
        .iter()
        .filter(|v| v.voting_power > 0)
        .filter_map(|v| v.consensus_key.map(|k| (k, v.voting_power)))
        .collect();
    set.sort_by_key(|&(key, _)| key);
    set
}

/// **The new set, resolved against the copied ledger**: every entry an
/// existing member named by one of its own member keys (a check that the
/// author named the member it means), Active, at the standing that pays to
/// rotate a key (`bond::established`, which is why a founding validator is a
/// founding seed member), with power and a consensus key no other member holds,
/// a member key nobody holds as one, and no rotation has parked; no member
/// named twice, no key named twice, and at least the floor the chain holds every
/// set to (`Params::min_validators`). The refusal names the entry.
pub fn resolve_validators(state: &State, entries: &[EdetGenesisEntry]) -> Result<BTreeMap<MemberId, u64>, String> {
    let mut set = BTreeMap::new();
    let mut keys: BTreeSet<[u8; 32]> = BTreeSet::new();
    for entry in entries {
        let id = entry.address.0;
        if entry.voting_power == 0 {
            return Err(format!(
                "the entry for member {id} names no power: a recovery names validators only; every member is \
                 already on the ledger"
            ));
        }
        if entry.voting_power > k::MAX_VALIDATOR_POWER {
            return Err(format!(
                "validator {id} names a voting power of {}, past the {} one validator may hold, which no node \
                 can build a set with",
                entry.voting_power,
                k::MAX_VALIDATOR_POWER
            ));
        }
        let Some(ck) = entry.consensus_key else {
            return Err(format!(
                "validator {id} has voting power and no consensus key: a validator whose signing key the ledger \
                 cannot name is one no certificate can be verified against"
            ));
        };
        let Some(member) = state.members.get(&id) else {
            return Err(format!(
                "the copied ledger holds no member {id}: a recovery seats nobody, it names its validators among the \
                 members the state holds"
            ));
        };
        if !member.has_key(&entry.public_key) {
            let whose = match state.member_of_key(&entry.public_key) {
                Some(other) if other == id => " (a rotation retired it)".to_string(),
                Some(other) => format!(" (it is member {other}'s)"),
                None => String::new(),
            };
            return Err(format!(
                "the member key {} named for validator {id} is not one of member {id}'s keys on the copied \
                 ledger{whose}: name one of its own, so the entry is the member its author means",
                hex32(&entry.public_key)
            ));
        }
        if member.status != MemberStatus::Active {
            return Err(format!(
                "member {id} is {:?} on the copied ledger, and a validator is an Active member",
                member.status
            ));
        }
        if !edet_state::bond::established(state, id) {
            return Err(format!(
                "member {id} is not established on the copied ledger: neither the seed's reach nor the negative \
                 debt it holds is at the floor. Its consensus key is rotated by a priced write, and a member with \
                 nothing to lose cannot pay for one: a compromised key could only be removed by a two-thirds vote"
            ));
        }
        if set.insert(id, entry.voting_power).is_some() {
            return Err(format!("member {id} is named twice: one member is one validator"));
        }
        if ck == entry.public_key || state.member_of_key(&ck).is_some() {
            return Err(format!(
                "validator {id}'s consensus key {} is a member key: a consensus key lives unencrypted on a host \
                 that answers the internet, and a member key signs obligations",
                hex32(&ck)
            ));
        }
        if !keys.insert(ck) {
            return Err(format!(
                "validator {id}'s consensus key {} is named for another validator too: one key is one validator",
                hex32(&ck)
            ));
        }
        if let Some(holder) = state.members.values().find(|m| m.id != id && m.consensus_key == Some(ck)) {
            return Err(format!(
                "validator {id}'s consensus key {} is member {}'s on the copied ledger: a consensus key another \
                 member holds is refused, as on the chain",
                hex32(&ck),
                holder.id
            ));
        }
        if let Some(holder) = state
            .members
            .values()
            .find(|m| m.pending_rotation.as_ref().is_some_and(|p| p.new_keys.contains(&ck)))
        {
            return Err(format!(
                "validator {id}'s consensus key {} waits in member {}'s key rotation: a claimed key, which the \
                 rotation's finalize would index a second time",
                hex32(&ck),
                holder.id
            ));
        }
    }
    // The chain's own floor, and never fewer than a real chain's: a
    // recovered chain is always a real one.
    let floor = state.params.min_validators.max(k::MIN_VALIDATORS_REAL_CHAIN as u64);
    if (set.len() as u64) < floor {
        return Err(format!(
            "the recovery names {} validator(s), and the chain holds every set to at least {floor} (its \
             min_validators, copied with its params, and never fewer than the {} a real chain is founded with)",
            set.len(),
            k::MIN_VALIDATORS_REAL_CHAIN
        ));
    }
    Ok(set)
}

/// Register the consensus key of each validator the new set names with
/// another key than the one on its row (`State::set_consensus_key`, which
/// refuses a key another member holds), **its proof of possession required
/// and checked** for the member's address on the NEW chain
/// (`engine_node::check_genesis_proof`): the proof is the key holder's
/// consent to the row it is registered on, which the seed members' assents
/// do not carry (they sign the set's keys and powers, not whose row each key
/// lands on). Asked at every load. A key the row already holds is left in
/// place and **needs no proof to load**, so a recovered genesis written
/// before `genesis recover` asked one for every entry still boots; a proof it
/// does carry is checked like any other, and `genesis recover` asks one of
/// every entry (`unproved_keys`). Every row the set does not name is left
/// alone: a lost validator's key stays registered on it.
pub fn set_consensus_keys(state: &mut State, entries: &[EdetGenesisEntry], chain_id: &str) -> Result<(), String> {
    for entry in entries {
        let (id, Some(ck)) = (entry.address.0, entry.consensus_key) else { continue };
        let held = state.members.get(&id).and_then(|m| m.consensus_key) == Some(ck);
        if held && entry.consensus_proof.is_none() {
            continue;
        }
        let address = state
            .members
            .get(&id)
            .and_then(|m| m.address)
            .ok_or_else(|| format!("validator {id} holds no address on the copied ledger"))?;
        let Some(proof) = &entry.consensus_proof else {
            return Err(format!(
                "validator {id} brings a consensus key the ledger does not hold for it, {}, with no proof of \
                 possession: nothing shows its holder gave it for member {id}'s row on chain \"{chain_id}\". Its \
                 holder proves it with `edet-node malachite prove --key FILE --chain-id {chain_id} --member {}`",
                hex32(&ck),
                address.iter().map(|b| format!("{b:02x}")).collect::<String>()
            ));
        };
        crate::engine_node::check_genesis_proof(id, &ck, chain_id, &address, proof)?;
        if held {
            continue;
        }
        state
            .set_consensus_key(id, ck)
            .map_err(|e| format!("the ledger refuses validator {id}'s consensus key {}: {e}", hex32(&ck)))?;
    }
    Ok(())
}

/// **A validator of the new set whose consensus key comes with no proof of
/// possession for the new chain**, with its address on the copied ledger and
/// whether the ledger already holds that key for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unproved {
    pub id: u64,
    pub address: Option<[u8; 20]>,
    /// The row already holds this key.
    pub held: bool,
}

/// **The validators the new set names with a consensus key and no proof of
/// possession**, each with its address on the copied ledger: what `genesis
/// recover` refuses, since a recovered chain is a real one and its holder's
/// proof is the consent to the row, as `SetConsensusKey`'s is. A key the
/// ledger already holds for the member is asked too: the set draws the
/// member's validator into a chain it may never have heard of, and its
/// operator's proof for THIS chain is what shows it agreed. (A genesis file
/// written before this was asked still loads: `set_consensus_keys`.)
pub fn unproved_keys(state: &State, entries: &[EdetGenesisEntry]) -> Vec<Unproved> {
    entries
        .iter()
        .filter(|e| e.consensus_proof.is_none())
        .filter_map(|e| {
            let ck = e.consensus_key?;
            let row = state.members.get(&e.address.0);
            Some(Unproved {
                id: e.address.0,
                address: row.and_then(|m| m.address),
                held: row.and_then(|m| m.consensus_key) == Some(ck),
            })
        })
        .collect()
}

/// A recovery is dated on or after the day of the old chain's last block. A
/// day after the machine's clock is the tool's warning and never a refusal:
/// a member's wallet refuses to sign a day in its future, and the boot reads
/// no clock, so this floor is what binds.
pub fn check_day(day: u64, halt_day: u64) -> Result<(), String> {
    if day < halt_day {
        return Err(format!(
            "the recovery is dated day {day} ({}), before day {halt_day} ({}), the day of the old chain's last \
             block: a recovery is dated on or after the halt",
            date_of_day(day),
            date_of_day(halt_day)
        ));
    }
    Ok(())
}

/// **One seed member's assent, verified**: a seed member of the copied ledger,
/// Active (a suspended one stays in the base and cannot assent, as on the
/// chain it assents to nothing but its own `Unsuspend`), signing with one of
/// its own member keys, over this recovery's digest for it. The refusal names
/// the member.
pub fn verify_assent(
    state: &State,
    request: &RecoveryRequest,
    assent: &EdetRecoveryAssent,
) -> Result<MemberId, String> {
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    let id = assent.member;
    let height = request.height;
    if !state.seed_members.contains_key(&id) {
        return Err(format!(
            "member {id} is not a seed member at height {height}: only the external seed votes on a recovery"
        ));
    }
    match state.members.get(&id).map(|m| m.status) {
        Some(MemberStatus::Active) => {}
        Some(MemberStatus::Suspended) => {
            return Err(format!(
                "member {id} is suspended at height {height}: its seed stays in the base and it cannot assent, as \
                 on the chain it assents to nothing but its own Unsuspend"
            ));
        }
        other => {
            return Err(format!(
                "member {id} is {} at height {height}, and only an Active seed member assents",
                other.map_or("not on the ledger".to_string(), |s| format!("{s:?}"))
            ));
        }
    }
    // One it signs with: a key a rotation retired still names the member and
    // signs nothing.
    if !state.members.get(&id).is_some_and(|m| m.has_key(&assent.key)) {
        return Err(format!(
            "the key {} that signed member {id}'s assent is not one of member {id}'s member keys at height {height}",
            hex32(&assent.key)
        ));
    }
    let verifies = VerifyingKey::from_bytes(&assent.key).ok().is_some_and(|key| {
        Signature::from_slice(&assent.signature).is_ok_and(|sig| key.verify(&request.digest(id), &sig).is_ok())
    });
    if !verifies {
        return Err(format!(
            "member {id}'s signature does not verify over this recovery: chain \"{}\" at height {height} ({}) to \
             chain \"{}\" under set {}, dated day {}",
            request.from_chain_id,
            hex32(&request.app_hash),
            request.to_chain_id,
            hex32(&request.fingerprint),
            request.day
        ));
    }
    Ok(id)
}

/// Every assent verified (`verify_assent`), each member once; the first
/// refusal refuses them all.
pub fn verify_assents(
    state: &State,
    request: &RecoveryRequest,
    assents: &[EdetRecoveryAssent],
) -> Result<BTreeSet<MemberId>, String> {
    let mut assenters = BTreeSet::new();
    for assent in assents {
        if assenters.contains(&assent.member) {
            return Err(format!("member {} assents twice: one member is one assent", assent.member));
        }
        assenters.insert(verify_assent(state, request, assent)?);
    }
    Ok(assenters)
}

/// The bar a recovery's assents are held to on its day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bar {
    /// Two thirds of the live roll, `>=` as an assent is compared: the bar for
    /// changing who orders the ledger.
    TwoThirds,
    /// Strictly more than half, once the chain has stood still more than
    /// `LEVY_FRANCHISE_TERMS` terms: at most one recovery can meet it.
    MoreThanHalf,
}

/// **The weight of a recovery's assents against the live roll**, as the tool
/// prints it and the boot holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct Quorum {
    /// The live roll at the certified height, minor units: every seed member
    /// as the chain counts a vote (`State::live_seed_minor`), an assenter with
    /// its silence set aside (`State::levy_live_seed_minor`).
    pub base: u64,
    /// What the assenters carry, minor units.
    pub mass: u64,
    /// The bar on the recovery's day.
    pub bar: Bar,
    /// Whether the assents meet it, never on a base of nothing.
    pub met: bool,
    /// The day the recovery is dated.
    pub day: u64,
    /// The day of the old chain's last block.
    pub halt_day: u64,
    /// `day − halt_day`.
    pub standstill_days: u64,
    /// The chain's term (`Params::min_maturity_epochs`).
    pub term: u64,
    /// The standstill past which more than half meets the bar:
    /// `LEVY_FRANCHISE_TERMS` terms.
    pub franchise_days: u64,
}

impl Quorum {
    /// `mass / base`, the share the bar is compared with; nothing on a base
    /// of nothing.
    pub fn share(&self) -> f64 {
        if self.base == 0 {
            0.0
        } else {
            self.mass as f64 / self.base as f64
        }
    }

    /// The first day more than half meets the bar.
    pub fn lowered_from(&self) -> u64 {
        self.halt_day.saturating_add(self.franchise_days).saturating_add(1)
    }

    /// The bar in words, with what moves it.
    pub fn bar_words(&self) -> String {
        match self.bar {
            Bar::TwoThirds => format!(
                "more than two thirds of the live roll, until the chain has stood still more than {} days ({} terms of {}): \
                 from day {} ({}) more than half",
                self.franchise_days,
                k::LEVY_FRANCHISE_TERMS,
                self.term,
                self.lowered_from(),
                date_of_day(self.lowered_from())
            ),
            Bar::MoreThanHalf => format!(
                "more than half of the live roll, the chain having stood still {} days, more than {} ({} terms of {})",
                self.standstill_days,
                self.franchise_days,
                k::LEVY_FRANCHISE_TERMS,
                self.term
            ),
        }
    }

    /// One sentence: what the assents carry against the roll, and whether
    /// that meets the bar on the recovery's day.
    pub fn verdict(&self) -> String {
        if self.base == 0 {
            return "the live roll at the certified height votes with nothing: a roll that votes with nothing \
                    recovers nothing"
                .to_string();
        }
        format!(
            "the assents carry {} of the live roll's {} ({:.1}%), {} the bar on day {} ({}): {}",
            State::from_minor(self.mass),
            State::from_minor(self.base),
            100.0 * self.share(),
            if self.met { "which meets" } else { "under" },
            self.day,
            date_of_day(self.day),
            self.bar_words()
        )
    }
}

/// **The quorum, as the chain counts a vote at the certified height.**
///
/// The base is the live roll: every seed member's `State::live_seed_minor`
/// (its declaration less stale lent levy debt, and nothing while its vote has
/// lapsed for silence), except an assenter's, which is
/// `State::levy_live_seed_minor` on both sides: its assent is a signature, and
/// on the chain a signature restores a lapsed vote before it is weighed
/// (`apply::assent`). A suspended member stays in the base. The mass is what
/// the assenters carry. The bar is more than two thirds
/// (`theta_adopt_validator`, strict as an assent compares), or, once the chain
/// has stood still more than `LEVY_FRANCHISE_TERMS × min_maturity_epochs` days
/// past its halt, more than half (`theta_adopt`): a set that will never sign
/// again stops holding the rest to two thirds, and more than half is a bar two
/// recoveries cannot both meet. A tie meets neither. A base of nothing meets
/// nothing.
pub fn quorum(state: &State, assenters: &BTreeSet<MemberId>, day: u64, halt_day: u64) -> Quorum {
    let base = state.seed_members.keys().fold(0u64, |sum, &id| {
        let counts = if assenters.contains(&id) { state.levy_live_seed_minor(id) } else { state.live_seed_minor(id) };
        sum.saturating_add(counts)
    });
    let mass = assenters
        .iter()
        .fold(0u64, |sum, &id| sum.saturating_add(state.levy_live_seed_minor(id)));
    let term = state.params.min_maturity_epochs;
    let franchise_days = k::LEVY_FRANCHISE_TERMS.saturating_mul(term);
    let standstill_days = day.saturating_sub(halt_day);
    let bar = if standstill_days > franchise_days { Bar::MoreThanHalf } else { Bar::TwoThirds };
    let share = if base == 0 { 0.0 } else { mass as f64 / base as f64 };
    let met = base > 0
        && (share > state.params.theta_adopt_validator
            || (bar == Bar::MoreThanHalf && share > state.params.theta_adopt));
    Quorum { base, mass, bar, met, day, halt_day, standstill_days, term, franchise_days }
}

/// One seed member as the roll counts it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RollEntry {
    pub member: MemberId,
    /// Its declared seed, minor units.
    pub declared: u64,
    /// What it counts with in the base, minor units.
    pub counts: u64,
    /// Its vote has lapsed for silence at the certified height.
    pub lapsed: bool,
    pub suspended: bool,
    pub assented: bool,
}

/// The roll at the certified height, as `quorum` counts it.
pub fn roll(state: &State, assenters: &BTreeSet<MemberId>) -> Vec<RollEntry> {
    state
        .seed_members
        .iter()
        .map(|(&id, &declared)| {
            let assented = assenters.contains(&id);
            RollEntry {
                member: id,
                declared,
                counts: if assented { state.levy_live_seed_minor(id) } else { state.live_seed_minor(id) },
                lapsed: state.vote_lapsed(id),
                suspended: state.members.get(&id).is_some_and(|m| m.status == MemberStatus::Suspended),
                assented,
            }
        })
        .collect()
}

/// The kernel's calendar day of a UTC date `YYYY-MM-DD`: `epoch_at` of noon
/// that day, or `None` for anything that is not a date from 1970 on.
pub fn day_of_date(text: &str) -> Option<u64> {
    let b = text.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let digits = |s: &str| (!s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())).then(|| s.parse::<u32>().ok())?;
    let (y, m, d) = (digits(&text[..4])?, digits(&text[5..7])?, digits(&text[8..])?);
    let days = days_from_civil(i64::from(y), m, d);
    if days < 0 || civil_from_days(days) != (i64::from(y), m, d) {
        return None;
    }
    Some(k::epoch_at((days as u64).saturating_mul(k::EPOCH_SECS).saturating_add(k::EPOCH_SECS / 2)))
}

/// The UTC date of calendar day `day`, `YYYY-MM-DD`.
pub fn date_of_day(day: u64) -> String {
    let (y, m, d) = civil_from_days(day.min(i64::MAX as u64) as i64);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Today's calendar day by this machine's clock: the day of today's UTC date.
pub fn today() -> u64 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    k::epoch_at(
        (secs / k::EPOCH_SECS)
            .saturating_mul(k::EPOCH_SECS)
            .saturating_add(k::EPOCH_SECS / 2),
    )
}

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's
/// `days_from_civil`).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = i64::from((m + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The inverse of `days_from_civil`.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::{counter_nonce, pubkey_of, sign_tx};
    use crate::engine_context::EdetAddress;
    use ed25519_dalek::{Signer as _, SigningKey};
    use edet_state::types::Party;
    use edet_state::Tx;

    const OLD: &str = "edet-old-chain";
    const NEW: &str = "edet-new-chain";
    /// The day the fixture chain's last block is dated.
    const HALT: u64 = 100;
    /// Five founders: four validators and a seed member that runs none.
    const SEEDS: [f64; 5] = [5000.0, 5000.0, 4000.0, 4000.0, 6000.0];

    fn member_secret(i: u8) -> [u8; 32] {
        [0xC0 + i; 32]
    }

    fn consensus_secret(i: u8) -> [u8; 32] {
        [0xD0 + i; 32]
    }

    /// A real chain's founding, by hand: members 0..=3 validate at power 1,
    /// member 4 seeds and runs no validator, the floor is a real chain's.
    fn old_state() -> State {
        let mut st = State { chain_id: OLD.into(), root_salt: [9; 32], ..Default::default() };
        st.params.min_validators = k::MIN_VALIDATORS_REAL_CHAIN as u64;
        for (i, &seed) in SEEDS.iter().enumerate() {
            let id = st
                .add_seed_member(vec![pubkey_of(&member_secret(i as u8))], seed)
                .expect("a founder");
            if i < 4 {
                st.set_consensus_key(id, pubkey_of(&consensus_secret(i as u8)))
                    .expect("a consensus key");
                st.set_genesis_validator(id, 1).expect("a validator");
            }
        }
        st
    }

    /// A state as a bundle would certify it, at height 9, its last block on
    /// the halt day.
    fn certified(state: State) -> Certified {
        Certified {
            height: 9,
            app_hash: crate::block::state_hash(&state).expect("a root"),
            halt_day: HALT,
            last_time_secs: k::epoch_start(HALT) + 5,
            state,
        }
    }

    /// Validator `id` with the consensus key of `consensus`, proved by its
    /// holder for the new chain and the member's address on the old ledger
    /// (a key the row already holds needs none, and its proof goes unread).
    fn entry(id: u8, consensus: [u8; 32]) -> EdetGenesisEntry {
        let public_key = pubkey_of(&member_secret(id));
        let address = State::address_of(OLD, &public_key);
        EdetGenesisEntry {
            address: EdetAddress(u64::from(id)),
            public_key,
            consensus_key: Some(pubkey_of(&consensus)),
            voting_power: 1,
            consensus_proof: Some(edet_state::possession::prove_consensus_key(&consensus, NEW, &address)),
        }
    }

    /// `set` with every proof of possession taken off.
    fn unproved(set: Vec<EdetGenesisEntry>) -> Vec<EdetGenesisEntry> {
        set.into_iter()
            .map(|e| EdetGenesisEntry { consensus_proof: None, ..e })
            .collect()
    }

    /// Members 0 and 1 keep their keys, member 3 lost its host and brings a
    /// new one, member 4 validates for the first time; member 2 is gone.
    fn new_set() -> Vec<EdetGenesisEntry> {
        vec![entry(0, consensus_secret(0)), entry(1, consensus_secret(1)), entry(3, [0xE3; 32]), entry(4, [0xE4; 32])]
    }

    /// **A recovery registers a new consensus key only as its holder proved
    /// it for the NEW chain, and asks that proof of every validator**: every
    /// entry of a set with no proof is one `genesis recover` refuses, the keys
    /// the ledger already holds for members 0 and 1 beside the new ones of 3
    /// and 4 (a re-founding drafts a member's validator into a chain its
    /// operator never saw, G7); proved for the new chain and the address the
    /// copied ledger holds, the new ones are registered; a proof for the old
    /// chain, or another member's address, is refused by name.
    ///
    /// Mutation that bites: check the proof against the copied state's
    /// chain id; the proof for the old chain registers. Skip the keys the row
    /// holds in `unproved_keys`; the held entries are not listed.
    #[test]
    fn a_recovery_registers_a_new_key_only_proved_for_the_new_chain() {
        use edet_state::possession::prove_consensus_key;
        let c = certified(old_state());
        let set = unproved(new_set());
        let listed: Vec<(u64, bool)> = unproved_keys(&c.state, &set).iter().map(|u| (u.id, u.held)).collect();
        assert_eq!(
            listed,
            vec![(0, true), (1, true), (3, false), (4, false)],
            "every validator is asked a proof, the keys the ledger holds included"
        );
        let address = |id: u64| c.state.members[&id].address.expect("an address");
        let secret = |id: u64| [0xE0 + id as u8; 32];
        let proved = new_set();
        assert!(unproved_keys(&c.state, &proved).is_empty());
        let mut st = c.state.clone();
        set_consensus_keys(&mut st, &proved, NEW).expect("proved for the new chain");
        assert_eq!(st.members[&3].consensus_key, Some(pubkey_of(&secret(3))));
        for (what, proof) in [
            ("the old chain", prove_consensus_key(&secret(3), OLD, &address(3))),
            ("another member", prove_consensus_key(&secret(3), NEW, &address(4))),
        ] {
            let mut stale = proved.clone();
            stale[2].consensus_proof = Some(proof);
            let refused = set_consensus_keys(&mut c.state.clone(), &stale, NEW).expect_err(what);
            assert!(refused.contains("genesis entry 3") && refused.contains("does not prove"), "{what}: {refused}");
        }
    }

    /// **A recovered genesis registers no new consensus key without its
    /// holder's proof, at every load** (DS-1): the seed members' assents sign
    /// the set's keys and powers, never whose row each key lands on, so a
    /// file naming member 3's new key with no proof, or with member 3's key
    /// on member 4's row, founds nothing; the same file with the proofs
    /// founds its chain. A kept key needs none.
    ///
    /// Mutation that bites: register an unproved key as before (`if let
    /// Some(proof)`); the unproved file founds a chain.
    #[test]
    fn a_recovered_genesis_without_a_new_keys_proof_founds_nothing() {
        let founds = |set: Vec<EdetGenesisEntry>| {
            let c = certified(old_state());
            let genesis = genesis_for(&c, set, &[0, 1, 3, 4], HALT);
            recover_with(c, &genesis)
        };
        let why = founds(unproved(new_set())).expect_err("an unproved new key");
        assert!(why.contains("validator 3") && why.contains("no proof of possession"), "{why}");
        let mut swapped = new_set();
        swapped[3].consensus_proof = swapped[2].consensus_proof;
        let why = founds(swapped).expect_err("member 3's proof on member 4's row");
        assert!(why.contains("genesis entry 4") && why.contains("does not prove"), "{why}");
        let mut kept_unproved = new_set();
        kept_unproved[0].consensus_proof = None;
        kept_unproved[1].consensus_proof = None;
        founds(kept_unproved).expect("a genesis written before a kept key was asked a proof still loads");
        // A proof it does carry is checked, as any other.
        let mut kept_wrong = new_set();
        let address = State::address_of(OLD, &pubkey_of(&member_secret(0)));
        kept_wrong[0].consensus_proof =
            Some(edet_state::possession::prove_consensus_key(&consensus_secret(0), OLD, &address));
        let why = founds(kept_wrong).expect_err("a kept key's proof for the old chain");
        assert!(why.contains("genesis entry 0") && why.contains("does not prove"), "{why}");
    }

    /// **A recovered genesis is held to the tool's other refusals at every
    /// load** (G3): a validator at a third of the power founds only where the
    /// file records `allow_blocking_power`, and a set under a real chain's
    /// floor is refused even where the copied ledger's own floor is lower.
    ///
    /// Mutation that bites: drop the `check_blocking_power` call from
    /// `recover`, or the real-chain floor from `resolve_validators`; the
    /// heavy validator, or the three, found a chain.
    #[test]
    fn a_recovered_genesis_is_held_to_the_ceremonys_refusals() {
        let found = |state: State, set: Vec<EdetGenesisEntry>, allow: bool| {
            let c = certified(state);
            let mut genesis = genesis_for(&c, set, &[0, 1, 3, 4], HALT);
            genesis.allow_blocking_power = allow;
            recover_with(c, &genesis)
        };
        let mut heavy = new_set();
        heavy[3].voting_power = 3;
        let why = found(old_state(), heavy.clone(), false).expect_err("a third of the power, not recorded");
        assert!(why.contains("validator 4 holds 3 of the 6") && why.contains("--allow-blocking-power"), "{why}");
        found(old_state(), heavy, true).expect("the file records the choice");

        let mut low = old_state();
        low.params.min_validators = 1;
        let why = found(low, new_set()[..3].to_vec(), false).expect_err("three validators");
        assert!(why.contains("names 3 validator(s)") && why.contains("never fewer than the 4"), "{why}");
    }

    fn request_for(c: &Certified, validators: &[EdetGenesisEntry], day: u64) -> RecoveryRequest {
        RecoveryRequest {
            from_chain_id: c.state.chain_id.clone(),
            height: c.height,
            app_hash: c.app_hash,
            to_chain_id: NEW.into(),
            fingerprint: set_fingerprint(validators),
            set: set_of(validators),
            day,
        }
    }

    fn sign(request: &RecoveryRequest, member: u8) -> EdetRecoveryAssent {
        let signer = SigningKey::from_bytes(&member_secret(member));
        EdetRecoveryAssent {
            member: u64::from(member),
            key: signer.verifying_key().to_bytes(),
            signature: signer.sign(&request.digest(u64::from(member))).to_bytes().to_vec(),
        }
    }

    fn genesis_for(c: &Certified, validators: Vec<EdetGenesisEntry>, assenters: &[u8], day: u64) -> EdetGenesis {
        let request = request_for(c, &validators, day);
        EdetGenesis {
            validators,
            seed_members: Vec::new(),
            chain_id: NEW.into(),
            root_salt: Some([0x42; 32]),
            min_validators: None,
            seal_amounts: None,
            term: None,
            allow_blocking_power: false,

            recovery: Some(EdetRecovery {
                from_chain_id: c.state.chain_id.clone(),
                height: c.height,
                app_hash: c.app_hash,
                day,
                bundle: String::new(),
                assents: assenters.iter().map(|&m| sign(&request, m)).collect(),
            }),
        }
    }

    fn recover_with(c: Certified, genesis: &EdetGenesis) -> Result<State, String> {
        let recovery = genesis.recovery.as_ref().expect("a recovery");
        recover(c, genesis, recovery, genesis.root_salt.expect("a salt")).map_err(|e| e.to_string())
    }

    fn refused_with(c: Certified, genesis: &EdetGenesis) -> String {
        recover_with(c, genesis).expect_err("refused")
    }

    /// A roll of seed members with these seeds and nothing else.
    fn roll_of(seeds: &[f64]) -> State {
        let mut st = State::default();
        for (i, &seed) in seeds.iter().enumerate() {
            st.add_seed_member(vec![pubkey_of(&member_secret(i as u8))], seed)
                .expect("a seed member");
        }
        st
    }

    fn set(ids: &[u64]) -> BTreeSet<MemberId> {
        ids.iter().copied().collect()
    }

    /// **An assent the ledger cannot count is refused by name**: by a member
    /// that is not a seed member, by a suspended one (which stays in the base),
    /// with a key that is not the member's, with a signature over another
    /// recovery, and a second time.
    ///
    /// Mutation that bites: drop the key check; member 1's assent signed with
    /// member 0's key verifies against that key and counts.
    #[test]
    fn an_assent_the_ledger_cannot_count_is_refused_by_name() {
        let mut state = old_state();
        let newcomer = state
            .add_seed_member(vec![pubkey_of(&member_secret(5))], 0.0)
            .expect("a member");
        assert!(!state.seed_members.contains_key(&newcomer), "fixture: a member that declares no seed");
        state.members.get_mut(&2).expect("member 2").status = MemberStatus::Suspended;
        let c = certified(state);
        let request = request_for(&c, &new_set(), HALT);

        let why = verify_assent(&c.state, &request, &sign(&request, 5)).expect_err("refused");
        assert!(why.contains("member 5 is not a seed member"), "{why}");
        let why = verify_assent(&c.state, &request, &sign(&request, 2)).expect_err("refused");
        assert!(why.contains("member 2 is suspended") && why.contains("stays in the base"), "{why}");
        let wrong_key = EdetRecoveryAssent { member: 1, ..sign(&request, 0) };
        let why = verify_assent(&c.state, &request, &wrong_key).expect_err("refused");
        assert!(why.contains("not one of member 1's member keys"), "{why}");
        let another_day = RecoveryRequest { day: HALT + 1, ..request.clone() };
        let why = verify_assent(&c.state, &request, &sign(&another_day, 0)).expect_err("refused");
        assert!(why.contains("member 0's signature does not verify"), "{why}");
        let truncated = EdetRecoveryAssent { signature: vec![1; 63], ..sign(&request, 0) };
        assert!(verify_assent(&c.state, &request, &truncated).is_err(), "a signature of 63 bytes");

        assert_eq!(verify_assent(&c.state, &request, &sign(&request, 0)), Ok(0), "control: an honest assent");
        let why = verify_assents(&c.state, &request, &[sign(&request, 0), sign(&request, 1), sign(&request, 0)])
            .expect_err("refused");
        assert!(why.contains("member 0 assents twice"), "{why}");
        assert_eq!(verify_assents(&c.state, &request, &[sign(&request, 0), sign(&request, 1)]), Ok(set(&[0, 1])));
    }

    /// **More than two thirds meets the bar, and exactly two thirds does
    /// not**, strict as an assent compares, and the refusal names the bar.
    ///
    /// Mutation that bites: compare with `>=`; the exact two thirds meets it.
    #[test]
    fn the_two_thirds_bar_is_met_above_two_thirds_and_not_at_it() {
        let exact = quorum(&roll_of(&[2000.0, 1000.0]), &set(&[0]), HALT, HALT);
        assert_eq!(
            (exact.bar, exact.base, exact.mass),
            (Bar::TwoThirds, State::to_minor(3000.0), State::to_minor(2000.0))
        );
        assert!(!exact.met, "exactly two thirds: {}", exact.verdict());
        let said = exact.verdict();
        assert!(said.contains("under the bar") && said.contains("more than two thirds"), "{said}");
        let above = quorum(&roll_of(&[2000.01, 999.99]), &set(&[0]), HALT, HALT);
        assert!(above.met, "{}", above.verdict());
    }

    /// **Once the chain has stood still more than `LEVY_FRANCHISE_TERMS`
    /// terms, more than half meets the bar, and exactly half does not**: on
    /// the last day of the standstill the bar is still two thirds.
    ///
    /// Mutation that bites: compare the share with `>=` under the lowered
    /// bar; exactly half meets it, and two recoveries could.
    #[test]
    fn after_three_terms_of_standstill_more_than_half_meets_the_bar_and_exactly_half_does_not() {
        let term = State::default().params.min_maturity_epochs;
        let still = k::LEVY_FRANCHISE_TERMS * term;
        let more = roll_of(&[1000.01, 999.99]);
        let at_the_edge = quorum(&more, &set(&[0]), HALT + still, HALT);
        assert_eq!(at_the_edge.bar, Bar::TwoThirds, "{still} days is not more than {still}");
        assert!(!at_the_edge.met, "{}", at_the_edge.verdict());
        let past = quorum(&more, &set(&[0]), HALT + still + 1, HALT);
        assert_eq!((past.bar, past.standstill_days), (Bar::MoreThanHalf, still + 1));
        assert!(past.met, "{}", past.verdict());
        let half = quorum(&roll_of(&[1000.0, 1000.0]), &set(&[0]), HALT + still + 1, HALT);
        assert!(!half.met, "exactly half: {}", half.verdict());
        assert!(half.verdict().contains("more than half"), "{}", half.verdict());
    }

    /// **A founder lapsed for silence at the certified height counts nothing
    /// in the base, unless it assents, and then counts whole**: its assent is
    /// a signature, which on the chain restores the vote before it is weighed.
    ///
    /// Mutation that bites: weigh an assenter on `live_seed_minor`; the lapsed
    /// founder's assent counts nothing and the two thirds is missed.
    #[test]
    fn a_founder_lapsed_for_silence_counts_nothing_unless_it_assents_and_then_whole() {
        // Member 1 a unit under the others, so 0 and 2 carry more than two
        // thirds: the bar is strict.
        let mut state = roll_of(&[1000.0, 999.0, 1000.0]);
        state.epoch = 1000;
        state.members.get_mut(&2).expect("member 2").last_signed_epoch = 1;
        assert!(state.vote_lapsed(2) && !state.vote_lapsed(0), "fixture: member 2 has been silent twelve terms");

        let without = quorum(&state, &set(&[0]), HALT, HALT);
        assert_eq!((without.base, without.mass), (State::to_minor(1999.0), State::to_minor(1000.0)));
        let lapsed = roll(&state, &set(&[0])).into_iter().find(|e| e.member == 2).expect("member 2");
        assert!(lapsed.lapsed && lapsed.counts == 0, "{lapsed:?}");

        let with = quorum(&state, &set(&[0, 2]), HALT, HALT);
        assert_eq!((with.base, with.mass), (State::to_minor(2999.0), State::to_minor(2000.0)));
        assert!(with.met, "{}", with.verdict());
        let assented = roll(&state, &set(&[0, 2]))
            .into_iter()
            .find(|e| e.member == 2)
            .expect("member 2");
        assert_eq!(assented.counts, State::to_minor(1000.0), "{assented:?}");
    }

    /// **A roll that votes with nothing recovers nothing**: zero is absorbing.
    #[test]
    fn a_roll_that_votes_with_nothing_recovers_nothing() {
        let mut state = roll_of(&[1000.0, 1000.0]);
        state.epoch = 1000;
        for id in [0, 1] {
            state.members.get_mut(&id).expect("a member").last_signed_epoch = 1;
        }
        let q = quorum(&state, &BTreeSet::new(), HALT + 1000, HALT);
        assert_eq!((q.base, q.met), (0, false));
        assert!(q.verdict().contains("votes with nothing"), "{}", q.verdict());
        let q = quorum(&State::default(), &BTreeSet::new(), HALT, HALT);
        assert!(!q.met && q.verdict().contains("votes with nothing"), "{}", q.verdict());
    }

    /// **A recovery is dated on or after the halt day**; a later day is no
    /// refusal at boot.
    #[test]
    fn a_day_before_the_halt_is_refused() {
        assert!(check_day(HALT - 1, HALT).expect_err("refused").contains("before day 100"));
        assert!(check_day(HALT, HALT).is_ok() && check_day(HALT + 5000, HALT).is_ok());
        let c = certified(old_state());
        let genesis = genesis_for(&c, new_set(), &[0, 1, 3, 4], HALT - 1);
        assert!(refused_with(c, &genesis).contains("before day 100"));
    }

    /// **A recovered genesis is refused at every door it can be refused at**,
    /// each by name: its chain id the old one, empty or the harness prefix; a
    /// field of the params; the published salt or none; a power-0 entry; a
    /// member key that is not the member's; a consensus key another member
    /// holds, or that is a member key; a member named twice; a set under the
    /// chain's floor; a member the write gate would not let rotate a key; a
    /// consensus key a rotation has parked; a height the bundle does not
    /// certify; assents under the bar.
    ///
    /// Mutation that bites: drop the parked-rotation check; member 3's new key,
    /// waiting in member 2's rotation, is registered.
    #[test]
    fn a_recovered_genesis_is_refused_at_every_door() {
        let base = || {
            let c = certified(old_state());
            let genesis = genesis_for(&c, new_set(), &[0, 1, 3, 4], HALT);
            (c, genesis)
        };
        let early = |edit: &dyn Fn(&mut EdetGenesis)| {
            let (_, mut genesis) = base();
            edit(&mut genesis);
            let recovery = genesis.recovery.clone().expect("a recovery");
            recovered_state(&genesis, &recovery).expect_err("refused").to_string()
        };
        assert!(early(&|g| g.chain_id = OLD.into()).contains("NEW chain id"));
        assert!(early(&|g| g.chain_id = String::new()).contains("names no chain id"));
        assert!(early(&|g| g.chain_id = "edet-dev-again".into()).contains("never the harness chain"));
        let params = early(&|g| {
            g.seed_members = vec![crate::engine_node::EdetGenesisSeedMember { address: EdetAddress(0), seed: 1.0 }];
            g.min_validators = Some(4);
            g.seal_amounts = Some(1.0);
            g.term = Some(30);
        });
        assert!(
            params.contains("seed_members, min_validators, seal_amounts, term") && params.contains("keeps its params"),
            "{params}"
        );
        assert!(early(&|g| g.min_validators = Some(4)).contains("names min_validators:"));
        assert!(early(&|g| g.seal_amounts = Some(0.0)).contains("names seal_amounts:"));
        assert!(early(&|g| g.term = Some(60)).contains("names term:"));
        assert!(early(&|g| g.root_salt = Some(edet_state::state::DEV_ROOT_SALT)).contains("PUBLISHED dev root_salt"));
        assert!(early(&|g| g.root_salt = None).contains("has no root_salt"));
        assert!(early(&|_| {}).contains("not a snapshot bundle"), "past every early door, the bundle is read");

        let with_set = |entries: Vec<EdetGenesisEntry>| {
            let (c, _) = base();
            let genesis = genesis_for(&c, entries, &[0, 1, 3, 4], HALT);
            refused_with(c, &genesis)
        };
        let mut powerless = new_set();
        powerless[3].voting_power = 0;
        assert!(with_set(powerless).contains("a recovery names validators only"));
        let mut overpowered = new_set();
        overpowered[3].voting_power = k::MAX_VALIDATOR_POWER + 1;
        assert!(with_set(overpowered).contains("past the 1000000 one validator may hold"));
        let mut misnamed = new_set();
        misnamed[2].public_key = pubkey_of(&member_secret(2));
        let why = with_set(misnamed);
        assert!(why.contains("not one of member 3's keys") && why.contains("member 2's"), "{why}");
        let mut squatted = new_set();
        squatted[2] = entry(3, consensus_secret(2));
        assert!(with_set(squatted).contains("is member 2's on the copied ledger"));
        let mut member_key = new_set();
        member_key[2].consensus_key = Some(pubkey_of(&member_secret(2)));
        assert!(with_set(member_key).contains("is a member key"));
        let mut twice = new_set();
        twice[3] = entry(3, [0xE5; 32]);
        assert!(with_set(twice).contains("member 3 is named twice"));
        assert!(with_set(new_set()[..3].to_vec()).contains("names 3 validator(s)"));

        let mut state = old_state();
        let idle = state
            .add_seed_member(vec![pubkey_of(&member_secret(5))], 0.0)
            .expect("a member");
        let c = certified(state);
        let mut entries = new_set();
        entries.push(entry(idle as u8, [0xE6; 32]));
        let genesis = genesis_for(&c, entries, &[0, 1, 3, 4], HALT);
        assert!(refused_with(c, &genesis).contains("member 5 is not established"));

        // A key a rotation has parked is claimed (`apply::key_is_claimed`):
        // registered as a consensus key here, the rotation's finalize would
        // index it a second time and halt every node.
        let mut state = old_state();
        state.members.get_mut(&2).expect("member 2").pending_rotation =
            Some(edet_state::types::PendingRotation { new_keys: vec![pubkey_of(&[0xE3; 32])], opened_epoch: 0 });
        let c = certified(state);
        let genesis = genesis_for(&c, new_set(), &[0, 1, 3, 4], HALT);
        assert!(refused_with(c, &genesis).contains("waits in member 2's key rotation"));

        let (c, mut genesis) = base();
        genesis.recovery.as_mut().expect("a recovery").height = 8;
        assert!(refused_with(c, &genesis).contains("names height 8"));
        let c = certified(old_state());
        let genesis = genesis_for(&c, new_set(), &[0, 1, 3], HALT);
        let why = refused_with(c, &genesis);
        assert!(why.contains("14000 of the live roll's 24000") && why.contains("two thirds"), "{why}");
    }

    /// **The recovery copies the certified state and edits four things**, end
    /// to end from an exported bundle through `genesis_state`: the old
    /// chain's rows, balances, epoch and clock stand; the chain id, the salt,
    /// the set and the consensus keys of the validators that bring new ones
    /// are the new chain's, a lost validator's key stays on its row, and the
    /// set builds. Undo the four and the bytes are the certified state's.
    #[test]
    fn a_recovery_copies_the_certified_state_and_rewrites_four_things() {
        let state = old_state();
        let signers: Vec<(u64, [u8; 32])> = (0..3u8).map(|i| (u64::from(i), consensus_secret(i))).collect();
        let t = k::epoch_start(HALT) + 5;
        let sale = sign_tx(
            OLD,
            Tx::Sale {
                seller: Party::Member(0),
                buyer: Party::Member(1),
                amount: 10.0,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            counter_nonce(1),
            HALT + 1,
            &[member_secret(0), member_secret(1)],
        )
        .expect("a sale signs");
        let bundle =
            crate::engine_malachite::certified_bundle(state, 0, vec![(t, vec![sale]), (t + 1, Vec::new())], &signers);
        let bytes = bundle.encode().expect("a bundle encodes");
        let c = certified_state(&bundle).expect("a certified bundle");
        assert_eq!((c.height, c.halt_day), (2, HALT));
        let certified_bytes = edet_state::codec::encode(&c.state).expect("encodes");

        let mut genesis = genesis_for(&c, new_set(), &[0, 1, 3, 4], HALT);
        genesis.recovery.as_mut().expect("a recovery").bundle =
            base64::engine::general_purpose::STANDARD.encode(&bytes);
        let recovered = crate::engine_node::genesis_state(&genesis).expect("the recovery founds its chain");

        assert_eq!((recovered.chain_id.as_str(), recovered.root_salt), (NEW, [0x42; 32]));
        assert_eq!(recovered.validators, [(0, 1), (1, 1), (3, 1), (4, 1)].into_iter().collect());
        assert_eq!(recovered.members[&3].consensus_key, Some(pubkey_of(&[0xE3; 32])), "member 3's new host");
        assert_eq!(recovered.members[&4].consensus_key, Some(pubkey_of(&[0xE4; 32])), "member 4 validates");
        assert_eq!(recovered.members[&2].consensus_key, Some(pubkey_of(&consensus_secret(2))), "a copy, never an edit");
        assert_eq!(recovered.contracts.len(), 1, "the old chain's row");
        assert_eq!((recovered.epoch, recovered.last_begin_secs), (c.state.epoch, c.state.last_begin_secs));
        EdetValidatorSet::from_state(&recovered).expect("the new set builds");

        let mut undone = recovered;
        undone.chain_id = c.state.chain_id.clone();
        undone.root_salt = c.state.root_salt;
        undone.validators = c.state.validators.clone();
        for id in [3, 4] {
            undone.members.get_mut(&id).expect("a member").consensus_key = c.state.members[&id].consensus_key;
        }
        assert_eq!(edet_state::codec::encode(&undone).expect("encodes"), certified_bytes, "nothing else moved");
    }

    #[test]
    fn a_date_is_the_kernels_day_of_its_noon() {
        assert_eq!(day_of_date("1970-01-01"), Some(0));
        assert_eq!(day_of_date("2026-10-08"), Some(20734));
        assert_eq!(date_of_day(20734), "2026-10-08");
        assert_eq!(date_of_day(day_of_date("2024-02-29").expect("a leap day")), "2024-02-29");
        for bad in ["2023-02-29", "2026-13-01", "2026-1-01", "26-10-08", "1969-12-31", "2026/10/08", "2026-10-0x"] {
            assert_eq!(day_of_date(bad), None, "{bad}");
        }
    }
}
