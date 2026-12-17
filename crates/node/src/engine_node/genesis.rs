//! The genesis and recovery files, the private key file's shape, and the checks that found
//! a ledger from them.

use serde::{Deserialize, Serialize};

use edet_state::state::DEV_ROOT_SALT;
use edet_state::State;

use crate::engine_context::EdetAddress;

// ---------------------------------------------------------------------------
// Genesis + private-key-file wire shapes
// ---------------------------------------------------------------------------

/// One genesis entry: a stable edet `MemberId`-derived address, the member
/// key it holds, the key its validator signs consensus with, and its voting
/// power. Deliberately NOT `malachitebft_test::Validator` (which has no
/// address field at all, deriving one from the key instead) — see this file's
/// own top doc comment.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EdetGenesisEntry {
    pub address: EdetAddress,
    /// The member key: what this founder signs `Sale` and
    /// `DeclareSeed` with. **It never goes on a server.**
    pub public_key: [u8; 32],
    /// The key this founder's VALIDATOR signs consensus with, if they run one.
    ///
    /// Separate from `public_key`, and the separation is the point: the
    /// consensus key lives unencrypted in `priv_validator_key.json` on a host
    /// that answers the internet. One key for both roles makes a validator host
    /// compromise hand the attacker the operator's economic identity, and makes
    /// restoring that founder's recovery phrase into the wallet turn a handset
    /// into a hot consensus key.
    ///
    /// `None` for a founder who runs no validator, which is how a community
    /// seats a funder with no infrastructure. A genesis entry with
    /// `voting_power > 0` and no consensus key is refused
    /// (`ET-VAL-NO-CONSENSUS-KEY`).
    #[serde(default)]
    pub consensus_key: Option<[u8; 32]>,
    pub voting_power: u64,
    /// **The consensus key's proof of possession**: its own signature over
    /// this chain's id and this member's address
    /// (`edet_state::possession::consensus_key_message`), the one a
    /// registration on a running chain carries. With it, a genesis names a
    /// key only as its holder gave it, for this member on this chain.
    /// Required by `genesis init` on a real chain, and by `genesis recover`
    /// and every load of a recovered genesis for a key the ledger does not
    /// already hold for the member (`recovery::set_consensus_keys`); checked
    /// wherever a founding genesis carries it, at every load. Absent from a
    /// founding genesis written before it was asked, which stays bootable.
    /// Hex in the file.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "proof_hex")]
    pub consensus_proof: Option<[u8; 64]>,
}

/// A proof of possession in a genesis file: 128 hex digits.
mod proof_hex {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(proof: &Option<[u8; 64]>, s: S) -> Result<S::Ok, S::Error> {
        match proof {
            Some(p) => s.serialize_str(&p.iter().map(|b| format!("{b:02x}")).collect::<String>()),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<[u8; 64]>, D::Error> {
        let Some(hex) = Option::<String>::deserialize(d)? else { return Ok(None) };
        super::parse_proof_hex(&hex).map(Some).map_err(serde::de::Error::custom)
    }
}

/// A proof of possession as `keygen --prove` and `malachite prove` print it:
/// 128 hex digits, the 64 bytes of the key's signature.
pub fn parse_proof_hex(hex: &str) -> Result<[u8; 64], String> {
    if hex.len() != 128 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("a proof of possession is 128 hex digits, not {:?}", hex));
    }
    let mut out = [0u8; 64];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// **Whether `proof` proves `key` for the member at `address` on
/// `chain_id`**, refused by name where it does not: what every load of a
/// genesis asks of every proof it carries, founding and recovered alike.
pub fn check_genesis_proof(
    member: u64,
    key: &[u8; 32],
    chain_id: &str,
    address: &[u8; 20],
    proof: &[u8; 64],
) -> Result<(), String> {
    if edet_state::possession::consensus_key_proves(key, chain_id, address, proof) {
        return Ok(());
    }
    Err(format!(
        "genesis entry {member}'s consensus key {} carries a proof of possession that does not prove it for member \
         address {} on chain \"{chain_id}\": a proof signed for another chain or member, or by another key. Its \
         holder proves it with `edet-node malachite prove --key FILE --chain-id {chain_id} --member {}`",
        crate::block::hex32(key),
        hex20(address),
        hex20(address)
    ))
}

fn hex20(bytes: &[u8; 20]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A founding seed member and the seed they declared, in denomination
/// units (§Adoption).
///
/// Named by ADDRESS — which is a `MemberId` — so a seed member must be one
/// of the genesis entries. Being a seed member is an economic position and running a
/// validator is an operational one, so the two sets need not overlap: a
/// genesis entry with `voting_power: 0` is a member and a seed member but
/// never a validator, which is exactly how a community seats a funder who
/// runs no infrastructure.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct EdetGenesisSeedMember {
    pub address: EdetAddress,
    /// The declared seed. **An accepted liability**: if the members this
    /// seed member backs fail, this much of the loss is theirs. It should name
    /// no amount anybody cannot bear.
    pub seed: f64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EdetGenesis {
    pub validators: Vec<EdetGenesisEntry>,
    /// The founding seed members and their seeds — **the only seed the
    /// community will ever have that it did not have to earn** (§Adoption).
    ///
    /// A community may leave this empty and it will work: every obligation is
    /// uncovered, borne bilaterally, which is an ordinary mutual-credit
    /// network. What it can never do is leave that state. With no seed there
    /// is no source arc, so no capacity, so nothing may be conferred, so no
    /// settlement stakes anything, so no member can ever declare a seed.
    /// **Zero is absorbing**, and the free-signature bound says no amount of
    /// subsequent trading substitutes for the seed.
    ///
    /// Size it to **peak simultaneous** covered credit, never annual volume:
    /// the seed is not consumed but reserved, released and reserved again, so
    /// it turns over once per settlement term — 12x a year at the maturity
    /// floor of 30 epochs, the fastest any chain admits, and 4x on 90-day
    /// terms. Err low — understating costs friction the uncovered tier
    /// absorbs, while overstating is the error with no later correction.
    ///
    /// `serde(default)` so a genesis file written before this field existed
    /// still loads, as a community that seeds nothing.
    #[serde(default)]
    pub seed_members: Vec<EdetGenesisSeedMember>,
    /// The chain id every transaction and consensus message signed
    /// against this genesis must bind to (`crate::block::tx_digest`,
    /// `engine_context::sign_bytes`) — genesis data, not something a running
    /// network can quietly change. `#[serde(default)]` so a genesis file
    /// written before this field existed still loads, falling back to the
    /// same default `edet_state::State::default()` carries — see
    /// `default_chain_id`.
    #[serde(default = "default_chain_id")]
    pub chain_id: String,
    /// The per-chain salt every state-root leaf is derived from
    /// (`edet_state::root`, the paper's §Implementation).
    /// Genesis data exactly like `chain_id`: validators holding different
    /// values compute different roots and cannot agree.
    ///
    /// `Option` + `serde(default)` so a genesis file written before the root
    /// existed still LOADS — and then `genesis_state` refuses it unless the
    /// chain is a dev one, rather than quietly substituting the published dev
    /// salt on a real network. Same shape as the dev-key tripwire below, and
    /// for the same reason: the safe fallback for a throwaway chain is the
    /// dangerous one for a real chain, so the chain id has to decide.
    #[serde(default)]
    pub root_salt: Option<[u8; 32]>,
    /// The validator floor the ledger holds every removal path to
    /// (`Params::min_validators`). The ceremony decides it because only the
    /// ceremony knows which kind of chain this is: `genesis init` writes
    /// `MIN_VALIDATORS_REAL_CHAIN` for a real chain and `MIN_VALIDATORS` for
    /// the dev one. Absent in a file written before the field existed, the
    /// chain id decides the same way (`genesis_state`).
    #[serde(default)]
    pub min_validators: Option<u64>,
    /// The `SealAmounts` charter policy at genesis: 1.0 seals precise amounts
    /// to the parties and validators, 0.0 serves them to every reader. A real
    /// chain seals unless the ceremony says otherwise (`--open-amounts`); the
    /// dev chain is open. Absent, the chain id decides.
    #[serde(default)]
    pub seal_amounts: Option<f64>,
    /// **The community's term**, in epochs (`Params::min_maturity_epochs`):
    /// the shortest maturity a purchase may name and how long negative debt
    /// lives. The ceremony's choice, between `MIN_TERM_EPOCHS` and the cover
    /// horizon, and fixed for the chain's life; absent, `MIN_MATURITY_EPOCHS`.
    #[serde(default)]
    pub term: Option<u64>,
    /// **The ceremony founded a validator holding a third of the power or
    /// more, in words** (`--allow-blocking-power`, written by `genesis init`
    /// and `genesis recover` when it is passed). Absent, not allowed: a
    /// release build refuses such a set at every load of a real chain, as the
    /// tools refuse to write it, so a file edited after the ceremony boots no
    /// veto it did not choose. Never written when false, so every genesis file
    /// without it reads and writes byte for byte as before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_blocking_power: bool,
    /// **A chain founded from another's last certified state**
    /// (`recovery::recovered_state`): absent on every chain a ceremony
    /// founded, and never written then, so every genesis file without it
    /// reads and writes byte for byte as before. Present, the state is the
    /// old chain's copied whole, and `validators` names the new set: existing
    /// members, each by one of its member keys, with the consensus key it
    /// votes with and its power. `seed_members`, `min_validators`,
    /// `seal_amounts` and `term` are refused beside it: a recovered chain
    /// keeps its params.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<EdetRecovery>,
}

/// **What a recovered genesis founds its chain from**, and the seed members
/// who said so (`recovery::recovered_state`, re-checked at every boot).
///
/// A chain whose validator set lost a third of its power for good commits
/// nothing, so no `ValidatorPower` proposal can ever enact: the ledger is
/// frozen with no door on it. The recovery is the door off it — a NEW chain
/// id, founded from the last state the old set certified, under a new set,
/// by enough of the external seed signing that very founding with their
/// member keys.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EdetRecovery {
    /// The chain whose state is copied. The new chain's id differs from it,
    /// so no signature made for one verifies on the other.
    pub from_chain_id: String,
    /// The height of that state: the last block the bundle carries, which the
    /// replay ends on, and on a halted chain the last its set certified.
    pub height: u64,
    /// That state's commitment, as `/head` served it on a node at that
    /// height: what the members compare before they sign.
    pub app_hash: [u8; 32],
    /// The calendar day the recovery is dated (`kernel::constants::epoch_at`),
    /// never before the day the old chain's last block was dated. The days
    /// between are the standstill that lowers the bar
    /// (`recovery::quorum`).
    pub day: u64,
    /// The exported bundle (`engine_malachite::SnapshotBundle`), in standard
    /// base64: the snapshot and every certified block above it, which every
    /// node replays at boot (`engine_malachite::certified_state`) and which
    /// must land on `height` and `app_hash`.
    pub bundle: String,
    /// The seed members' signatures over this recovery
    /// (`attest::recovery_digest`), verified and weighed at every boot.
    pub assents: Vec<EdetRecoveryAssent>,
}

/// One seed member's assent to a recovery.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EdetRecoveryAssent {
    /// The member assenting: a seed member, Active at the certified height.
    pub member: u64,
    /// The member key that signed: one of that member's own keys on the
    /// copied ledger.
    pub key: [u8; 32],
    /// Ed25519, 64 bytes, over `attest::recovery_digest` for this member.
    pub signature: Vec<u8>,
}

/// `serde(default)` value for `EdetGenesis::chain_id` — mirrors
/// `crate::block::DEV_CHAIN_ID`/`State::default()`'s own default, so an
/// old genesis file missing this field loads onto the same chain a fresh
/// dev genesis would have used anyway.
fn default_chain_id() -> String {
    crate::block::DEV_CHAIN_ID.to_string()
}

/// Seat every entry of a DEV genesis as a founding seed member.
///
/// Without a seed a chain is inert by arithmetic — no source arc means no
/// capacity, so nothing is conferrable, so no member has bond headroom and the
/// ingress screen refuses every bonded transition. A dev genesis with no
/// seed member describes a community that cannot transact, which would make
/// every harness measure the same zero and pass.
///
/// Dev only, and it must stay that way: on a real chain the founding
/// seed members are the most consequential decision of the whole ceremony
/// (§Adoption), agreed out of band and named explicitly with `--seed-member`. A
/// default seed is exactly the thing that must never exist there.
#[cfg(any(test, feature = "serve"))]
pub fn dev_seed_members(validators: &[EdetGenesisEntry]) -> Vec<EdetGenesisSeedMember> {
    validators
        .iter()
        .map(|v| EdetGenesisSeedMember { address: v.address, seed: crate::serve::DEV_SEED })
        .collect()
}

/// The private-key file's on-disk shape: the raw 32-byte Ed25519 secret,
/// under the field name `seed` that every existing key file carries.
/// `ed25519_dalek::SigningKey` itself carries no `serde` impl (this crate's
/// `ed25519-dalek` dependency does not turn on that feature — see
/// `Cargo.toml`), so this is the wire shape `Node::PrivateKeyFile` needs.
#[derive(Clone, Serialize, Deserialize)]
pub struct EdetPrivateKeyFile {
    #[serde(rename = "seed")]
    pub secret: [u8; 32],
}

/// The one test for "is this a throwaway harness chain", shared by every
/// exemption that turns on it — the root-salt fallback in `genesis_state` and
/// the published-dev-key tripwire in `EdetApp::start`. EXACT equality with
/// `block::DEV_CHAIN_ID`, never a prefix: `starts_with("edet-dev")` also
/// matches `edet-devon-mutual-credit` and `edet-development-fund`, which are
/// ordinary real chain ids that happen to begin with those eight characters
/// — and matching them silently disabled both protections for that chain's
/// whole life. Every dev genesis this crate generates (`write_testnet`,
/// `write_solo_home_on`) carries exactly `DEV_CHAIN_ID`, so the exact test
/// covers all of them; a `--dev` chain given some other id is treated as
/// real, which is the safe direction (it must then carry its own salt and
/// its own keys).
pub fn is_dev_chain(chain_id: &str) -> bool {
    chain_id == crate::block::DEV_CHAIN_ID
}

/// True iff `pk` equals `pubkey_of(dev_secret(i))` for some `i in 0..=255` —
/// the dev-key tripwire. `dev_secret`'s entropy (`block::dev_entropy`,
/// `[i+1; 16]`) is DELIBERATELY published — every dev harness in this crate
/// prints the resulting recovery phrases (`dev_phrases`) so a founder can be
/// restored from nothing but its index — so any key equal to one of these
/// 256 is, by construction, known to everyone and secures nothing. Checked
/// at `EdetApp::start`, not at `genesis_state`: `genesis_state` also builds
/// the harness's own dev genesis (`is_dev_chain`), which legitimately uses
/// these keys, so the chain-id exemption has to live where both pieces of
/// context — the key AND the chain id — are in hand together.
pub fn is_dev_key(pk: &[u8; 32]) -> bool {
    (0..=255u8).any(|i| {
        &crate::block::pubkey_of(&crate::block::dev_secret(i)) == pk
            || &crate::block::pubkey_of(&crate::block::dev_consensus_secret(i)) == pk
    })
}

/// the tripwire as a function of the genesis alone, so it is reachable
/// without standing up an engine: refuse a genesis that claims a real chain
/// id while any of its validators holds one of the published dev keys. Both
/// halves of the decision — the key and the chain id — are here, which is why
/// this lives beside `is_dev_chain` rather than inside `genesis_state` (which
/// legitimately builds the harness's own dev genesis).
pub(super) fn refuse_published_dev_keys(genesis: &EdetGenesis) -> eyre::Result<()> {
    if is_dev_chain(&genesis.chain_id) {
        return Ok(());
    }
    // BOTH keys, because both are keys a real network's security rests on and
    // only one of them was checked while they were the same key.
    if let Some(offender) = genesis
        .validators
        .iter()
        .find(|v| is_dev_key(&v.public_key) || v.consensus_key.is_some_and(|k| is_dev_key(&k)))
    {
        return Err(eyre::eyre!(
            "genesis validator {} uses a dev key (derived from published entropy — block::dev_secret) on chain_id \"{}\", which is not a dev chain; generate a real key for every validator before this network can start",
            offender.address.0,
            genesis.chain_id
        ));
    }
    Ok(())
}

/// Build the `edet_state::State` a genesis file describes: every entry
/// becomes a genesis member (Active, at its recorded key) and a genesis
/// validator at its recorded power, added strictly in ascending `address`
/// order so `add_genesis_member`'s sequentially assigned `MemberId`s land
/// exactly on the addresses the genesis file itself declares (`EdetAddress`
/// IS a `MemberId` — `engine_context.rs`).
/// The founding roll, checked as a SUM.
///
/// Every ingress refuses an amount the boundary cannot name, one amount at a
/// time, and every one of them was written for a payload two parties signed.
/// A genesis has neither: it is a ceremony, and it seats the whole roll at
/// once. Ten founders each comfortably inside the ceiling still sum past it,
/// and the roll is what governance weight, the amendment rate and every
/// capacity in the community are a fraction OF — so this is where the total is
/// asked about, in `u128`, before a single account exists.
///
/// One function for two doors: `genesis init` asks it while authoring the file
/// and `genesis_state` asks it again at boot, because a file can be
/// hand-edited between the two.
pub fn check_seed_total(seeds: impl IntoIterator<Item = f64>) -> Result<(), String> {
    let total: u128 = seeds.into_iter().map(|s| State::to_minor(s) as u128).sum();
    let ceiling = edet_kernel::constants::MAX_AMOUNT_MINOR;
    if total > ceiling as u128 {
        return Err(format!(
            "the founding seed members declare {} between them, and the ledger cannot name more than {} — \
             amounts cross the wire as major-unit floats, and past that figure the conversion back is no \
             longer exact. Size the seed to PEAK SIMULTANEOUS covered credit, not to annual volume.",
            State::from_minor((total.min(u64::MAX as u128)) as u64),
            State::from_minor(ceiling)
        ));
    }
    Ok(())
}

/// **A founding seed member holding half or more of the seed is said, never
/// refused.** Every bar is strict, so a member holding exactly half of the
/// external seed is one no act passes without, and with two equal founders
/// neither enacts anything alone; one holding more than half carries every act
/// of the half class (a constant, a corridor's forwarding, the arbitration
/// quorum) alone, and more than two thirds (a sole seed member, say) the acts
/// that change who orders the ledger as well. A community may choose it, so
/// `genesis init` writes the sentence to standard error and goes on; the
/// advice it repeats is five seed members or more, none holding a third.
pub fn seed_concentration_warning(seed_members: &[EdetGenesisSeedMember]) -> Option<String> {
    let minor = |m: &EdetGenesisSeedMember| u128::from(State::to_minor(m.seed));
    let total: u128 = seed_members.iter().map(minor).sum();
    let holder = seed_members.iter().find(|m| 2 * minor(m) >= total && total > 0)?;
    Some(format!(
        "warning: seed member {} declares {} of the {} the founding seed members declare, half or more. Every \
         bar is strict, so no act passes without a member holding half of the seed; one holding more than half \
         enacts every ordinary act alone (a constant, a corridor's forwarding, the arbitration quorum), and more \
         than two thirds carries the acts that change who orders the ledger as well. Found with five seed members \
         or more, none holding a third.",
        holder.address.0,
        State::from_minor(minor(holder) as u64),
        State::from_minor(total.min(u128::from(u64::MAX)) as u64),
    ))
}

/// The top-level keys of a genesis file: `EdetGenesis`'s fields, by their
/// serialized names (`the_genesis_keys_are_the_structs_fields` holds the list
/// to the struct). A key outside them is read as nothing.
pub const GENESIS_KEYS: [&str; 9] = [
    "validators",
    "seed_members",
    "chain_id",
    "root_salt",
    "min_validators",
    "seal_amounts",
    "term",
    "allow_blocking_power",
    "recovery",
];

/// **A genesis that names no seed member**, in words: legal, and a community
/// that can never leave it. Said wherever a genesis is read (`genesis init`,
/// `malachite init`, every start), never refused.
pub fn empty_roll_warning() -> String {
    // Legal, and it works — every obligation uncovered, borne bilaterally, an
    // ordinary mutual-credit network. But it is a state the community can
    // never LEAVE: with no seed there is no source arc, so no capacity, so
    // nothing conferrable, so no settlement stakes anything, so nobody can
    // ever declare a seed. Warned rather than refused, because it is a choice
    // a community is entitled to make and must make knowing that no amount of
    // subsequent trading substitutes for a seed.
    "warning: this genesis names no seed member (--seed-member). This community will seed NOTHING: every \
     obligation uncovered, every capacity permanently zero, and no member will ever be able to declare a seed. \
     Zero is absorbing — see the paper's §Adoption."
        .to_string()
}

/// **What a genesis file says that it does not found**, one sentence each, for
/// whoever reads it to see before the chain starts: every top-level key this
/// build does not read (a misspelt `seed_members` is read as absent, and a
/// file with none founds a community that seeds nothing), and an empty roll.
/// Nothing is refused, so a file written by an older build loads as it did.
/// `raw` is the file's text, `genesis` what it parsed to.
pub fn genesis_warnings(raw: &str, genesis: &EdetGenesis) -> Vec<String> {
    let mut said = Vec::new();
    if let Ok(top) = serde_json::from_str::<std::collections::BTreeMap<String, serde::de::IgnoredAny>>(raw) {
        for key in top.keys().filter(|k| !GENESIS_KEYS.contains(&k.as_str())) {
            said.push(format!(
                "warning: this genesis carries the key {key:?}, which this build does not read: it founds nothing, \
                 and a misspelt key leaves its field at its default. The keys it reads are {}.",
                GENESIS_KEYS.join(", ")
            ));
        }
    }
    if genesis.recovery.is_none() && genesis.seed_members.is_empty() {
        said.push(empty_roll_warning());
    }
    said
}

/// **The state-root salt a genesis names** (the paper's §Implementation),
/// refused unset, all-zero, or the published dev salt off the dev chain. A real
/// chain must carry its own: the dev value is published, and a published
/// salt lets anyone holding one inclusion proof brute-force the sibling
/// hashes travelling with it and read the neighbouring records. A dev
/// chain may fall back to it, because a dev chain's privacy is already nil
/// (`block::dev_secret`) and reproducible roots across runs are worth more
/// there than a secret that is not one.
///
/// The gate is on the salt's VALUE, not merely on the field being
/// present. A genesis adapted from a dev one — copy the file, change the
/// chain id, keep everything else — carries `Some(DEV_ROOT_SALT)`, which
/// a presence-only check waves through: the resulting chain agrees with
/// itself, every proof verifies, and every proof it ever issues is
/// unblinded to anyone who has read this source. Refusing the published
/// value by name is the only form of this check that catches that.
pub(crate) fn root_salt_of(genesis: &EdetGenesis) -> eyre::Result<[u8; 32]> {
    let dev_chain = is_dev_chain(&genesis.chain_id);
    match genesis.root_salt {
        Some(salt) if salt == [0u8; 32] => Err(eyre::eyre!(
            "genesis for chain \"{}\" carries an all-zero root_salt — that is an unset field, not a secret; \
             `edet-node genesis init` draws one from the OS RNG",
            genesis.chain_id
        )),
        Some(salt) if !dev_chain && salt == DEV_ROOT_SALT => Err(eyre::eyre!(
            "genesis for chain \"{}\" carries the PUBLISHED dev root_salt (edet_state::state::DEV_ROOT_SALT) — \
             it is a constant in this crate's source, so every inclusion proof this chain issues would let any \
             reader brute-force the sibling leaves travelling with it. Draw a real one with \
             `edet-node genesis init`; see the paper's §Implementation",
            genesis.chain_id
        )),
        Some(salt) => Ok(salt),
        None if dev_chain => Ok(DEV_ROOT_SALT),
        None => Err(eyre::eyre!(
            "genesis for chain \"{}\" has no root_salt — a real chain must carry its own 32-byte state-root salt \
             (`edet-node genesis init` writes one). Falling back to the published dev salt would make every \
             inclusion proof leak the records of the leaves next to it; see the paper's §Implementation",
            genesis.chain_id
        )),
    }
}

/// **The fewest validators with power a real chain is founded with**: BFT
/// tolerates `f` faults out of `3f + 1`, so `MIN_VALIDATORS_REAL_CHAIN` is the
/// smallest set that tolerates one, and a set that tolerates none is a single
/// point of failure wearing a quorum. Asked by `genesis init` and by every
/// load of a real chain's founding genesis in a release build.
pub fn check_validator_floor(chain_id: &str, powered: usize) -> Result<(), String> {
    let floor = edet_kernel::constants::MIN_VALIDATORS_REAL_CHAIN;
    if powered < floor {
        return Err(format!(
            "chain \"{chain_id}\" names {powered} validator(s) with voting power, and a real chain needs at least \
             {floor} (BFT tolerates f faults out of 3f+1, so {floor} is the smallest set that tolerates one). Pass \
             --dev for a throwaway chain, or seat more validators."
        ));
    }
    Ok(())
}

/// **No validator holds a third of the power, unless the ceremony said so in
/// words** (`allowed`, `--allow-blocking-power`): a commit needs more than two
/// thirds, so one validator at a third is a veto over every block and over
/// every change to the set, whose enacting block the old set must commit.
/// `powers` are (member, power). Asked by `genesis init`, `genesis recover`
/// and every load of a real chain's genesis that did not record the choice.
pub fn check_blocking_power(powers: impl IntoIterator<Item = (u64, u64)>, allowed: bool) -> Result<(), String> {
    if allowed {
        return Ok(());
    }
    let powers: Vec<(u64, u64)> = powers.into_iter().collect();
    let total: u128 = powers.iter().map(|&(_, p)| u128::from(p)).sum();
    if let Some((id, power)) = powers.iter().find(|&&(_, p)| 3 * u128::from(p) >= total && p > 0) {
        return Err(format!(
            "validator {id} holds {power} of the {total} voting power, a third or more. A commit needs more than \
             two thirds, so this one validator could stop every block and every change to the validator set, whose \
             enacting block the old set must commit. Split the power so no validator reaches a third, or pass \
             --allow-blocking-power to found the chain so anyway, which the genesis then records."
        ));
    }
    Ok(())
}

/// **What `genesis init` refuses on a real chain, asked again of the file**:
/// fewer validators with power than the real-chain floor
/// (`check_validator_floor`), a `min_validators` below it, a validator at a
/// third of the power the file does not record as chosen
/// (`check_blocking_power`), and a founding validator the seed does not
/// establish (`check_founding_validators_seed`). A file can be edited between
/// the ceremony and the boot, and nothing else shows an operator the powers,
/// the floor or the roll it carries.
fn check_founding_ceremony(genesis: &EdetGenesis, min_validators: u64) -> Result<(), String> {
    let powered = genesis.validators.iter().filter(|v| v.voting_power > 0).count();
    check_validator_floor(&genesis.chain_id, powered)?;
    let floor = edet_kernel::constants::MIN_VALIDATORS_REAL_CHAIN as u64;
    if min_validators < floor {
        return Err(format!(
            "genesis for chain \"{}\" names min_validators {min_validators}, and a real chain holds every set to at \
             least {floor}: below it free exits shrink the set past the smallest one that tolerates a fault",
            genesis.chain_id
        ));
    }
    check_blocking_power(
        genesis.validators.iter().map(|v| (v.address.0, v.voting_power)),
        genesis.allow_blocking_power,
    )?;
    check_founding_validators_seed(&genesis.validators, &genesis.seed_members)
}

/// **The state a genesis founds**, as the build this runs in loads it
/// (`genesis_state_for`).
pub fn genesis_state(genesis: &EdetGenesis) -> eyre::Result<State> {
    genesis_state_for(genesis, cfg!(debug_assertions))
}

/// `genesis_state`, with the build named: **a release build on a real chain
/// refuses a founding genesis `genesis init` would not have written**
/// (`check_founding_ceremony`), as it refuses a harness override
/// (`refuse_harness_overrides`); a debug build, the one every engine harness
/// runs, founds the single-validator chains of their own the corridor
/// harnesses need. A validator is a release build. A recovered genesis is
/// held to its own tool's refusals in either build (`recovery::recover`).
pub fn genesis_state_for(genesis: &EdetGenesis, debug_build: bool) -> eyre::Result<State> {
    // A recovered chain is founded from a certified state, never from the
    // entries: its own checks, in their own order.
    if let Some(recovery) = &genesis.recovery {
        return crate::recovery::recovered_state(genesis, recovery);
    }
    if genesis.chain_id.is_empty() {
        return Err(eyre::eyre!(
            "genesis chain_id must not be empty — an unset chain id lets a signed transaction or vote replay onto any other network that also left it unset"
        ));
    }
    let dev_chain = is_dev_chain(&genesis.chain_id);
    let root_salt = root_salt_of(genesis)?;
    // The founding seeds, indexed by address so the member loop can seat
    // each one as it creates the account. Validated first, before a single
    // account exists, because a genesis that names a seed for somebody who
    // is not a member is a file the operators mis-assembled and must fix — not
    // something to discover halfway through building the state.
    let mut seeds: std::collections::BTreeMap<u64, f64> = std::collections::BTreeMap::new();
    for seed_member in &genesis.seed_members {
        if !genesis.validators.iter().any(|v| v.address == seed_member.address) {
            return Err(eyre::eyre!(
                "genesis seed member {} is not one of the genesis entries — a seed member must be a member of \
                 the community it stands behind; add them with voting_power 0 if they run no validator",
                seed_member.address.0
            ));
        }
        if !State::amount_representable(seed_member.seed) {
            return Err(eyre::eyre!(
                "genesis seed member {} declares a seed of {} — a declared seed is an accepted liability and \
                 must be a finite, non-negative amount the ledger can name (at most {})",
                seed_member.address.0,
                seed_member.seed,
                State::from_minor(edet_kernel::constants::MAX_AMOUNT_MINOR)
            ));
        }
        if seeds.insert(seed_member.address.0, seed_member.seed).is_some() {
            return Err(eyre::eyre!(
                "genesis names seed member {} twice — which of the two seeds is the accepted liability is \
                 exactly the question a founding ceremony must not leave open",
                seed_member.address.0
            ));
        }
    }

    check_seed_total(seeds.values().copied()).map_err(|e| eyre::eyre!("{e}"))?;

    let mut state = State { chain_id: genesis.chain_id.clone(), root_salt, ..Default::default() };
    // The two policies the ceremony decides and the state machine cannot see.
    // A file that names neither is read the way `genesis init` would have
    // written it for this chain id.
    state.params.min_validators = genesis.min_validators.unwrap_or(if dev_chain {
        edet_kernel::constants::MIN_VALIDATORS as u64
    } else {
        edet_kernel::constants::MIN_VALIDATORS_REAL_CHAIN as u64
    });
    state.params.seal_amounts = genesis.seal_amounts.unwrap_or(if dev_chain { 0.0 } else { 1.0 });
    if !(0.0..=1.0).contains(&state.params.seal_amounts) {
        return Err(eyre::eyre!(
            "genesis for chain \"{}\" names seal_amounts {} — the charter policy is a value in [0, 1]",
            genesis.chain_id,
            state.params.seal_amounts
        ));
    }
    if let Some(term) = genesis.term {
        let horizon = state.params.cover_horizon_epochs();
        if !(edet_kernel::constants::MIN_TERM_EPOCHS..=horizon).contains(&term) {
            return Err(eyre::eyre!(
                "genesis for chain \"{}\" names a term of {term} epochs — a term is at least {} (every window \
                 read against it must fit inside) and at most the cover horizon of {horizon}, or no purchase \
                 is covered",
                genesis.chain_id,
                edet_kernel::constants::MIN_TERM_EPOCHS
            ));
        }
        state.params.min_maturity_epochs = term;
    }
    if !dev_chain && !debug_build {
        check_founding_ceremony(genesis, state.params.min_validators).map_err(|e| eyre::eyre!("{e}"))?;
    }
    for entry in &genesis.validators {
        let seed = seeds.get(&entry.address.0).copied().unwrap_or(0.0);
        let id = state.add_seed_member(vec![entry.public_key], seed)?;
        if id != entry.address.0 {
            return Err(eyre::eyre!(
                "genesis members must be listed in ascending address order: expected id {} for address {}, got {id}",
                entry.address.0,
                entry.address.0
            ));
        }
        if let Some(ck) = entry.consensus_key {
            if ck == entry.public_key {
                return Err(eyre::eyre!(
                    "genesis entry {} uses one key for both its member identity and its validator: a consensus key \
                     lives unencrypted on a host that answers the internet, and a member key signs obligations",
                    entry.address.0
                ));
            }
            if let Some(proof) = &entry.consensus_proof {
                let address = state
                    .members
                    .get(&id)
                    .and_then(|m| m.address)
                    .ok_or_else(|| eyre::eyre!("genesis entry {id} was seated with no address"))?;
                check_genesis_proof(id, &ck, &genesis.chain_id, &address, proof).map_err(|e| eyre::eyre!("{e}"))?;
            }
            state.set_consensus_key(id, ck)?;
        } else if entry.consensus_proof.is_some() {
            return Err(eyre::eyre!(
                "genesis entry {} carries a proof of possession and no consensus key: a proof is for a key",
                entry.address.0
            ));
        }
        // A genesis entry with zero power is a member but NOT a validator —
        // the community's charter validators are a subset of its members.
        if entry.voting_power > 0 {
            if entry.consensus_key.is_none() {
                return Err(eyre::eyre!(
                    "genesis validator {} has voting power but no consensus_key — a validator whose signing key the \
                     ledger cannot name is one no certificate can be verified against",
                    entry.address.0
                ));
            }
            state.set_genesis_validator(id, entry.voting_power)?;
        }
    }
    Ok(state)
}

/// **What a genesis founds, as every founder checks it**: the roll (each
/// seed member's id, address, declared seed and share of the roll), the
/// validator set (each member's power and share of the power), the term, the
/// validator floor and whether amounts are sealed, read off the state the
/// genesis loads to. `genesis init` and `malachite init` print it: the file
/// carries no founder's signature over its line, so a roll that differs from
/// what the founders agreed is caught by a founder reading it, or not at all.
pub fn founding_roll(state: &State) -> Vec<String> {
    let pct = |part: u128, whole: u128| if whole == 0 { 0.0 } else { part as f64 * 100.0 / whole as f64 };
    let roll: u128 = state.seed_members.values().map(|&s| u128::from(s)).sum();
    let power: u128 = state.validators.values().map(|&p| u128::from(p)).sum();
    let mut out = vec![format!(
        "the roll, {} seed member(s) declaring {} between them:",
        state.seed_members.len(),
        State::from_minor(roll.min(u128::from(u64::MAX)) as u64)
    )];
    for (&id, &seed) in &state.seed_members {
        let address = state
            .members
            .get(&id)
            .and_then(|m| m.address)
            .map_or_else(String::new, |a| hex20(&a));
        out.push(format!(
            "  member {id} at {address}: seed {}, {:.2}% of the roll",
            State::from_minor(seed),
            pct(u128::from(seed), roll)
        ));
    }
    out.push(format!("the validator set, {} validator(s) holding {power} voting power:", state.validators.len()));
    for (&id, &p) in &state.validators {
        out.push(format!("  member {id}: power {p}, {:.2}% of the power", pct(u128::from(p), power)));
    }
    out.push(format!(
        "the term: {} epochs; the validator floor: {} (no removal takes the set below it); amounts {}",
        state.params.min_maturity_epochs,
        state.params.min_validators,
        if state.params.seal_amounts >= 0.5 {
            "SEALED to the parties and the validators in the views a node serves"
        } else {
            "OPEN: every view serves them to every reader"
        }
    ));
    out
}

/// **Every founding validator is a founding seed member, with a seed that
/// establishes it** — the ceremony's rule, asked by `genesis init`.
///
/// A validator's consensus key is registered and rotated by `SetConsensusKey`,
/// a priced write, and a genesis row holds no seat slot and no allowance until
/// the seed reaches it (`bond::established`). A founding validator the seed
/// reaches nowhere could therefore never rotate a compromised key: the only
/// way out would be a two-thirds removal. Its own seed counts towards its
/// reach (`State::seed_reach`), so a seed of at least
/// `v_base × ESTABLISHED_FRACTION` is the cheapest standing a ceremony can
/// give, and it is a declared liability, which is what an institution that
/// orders the ledger is expected to carry anyway.
///
/// Asked of the ceremony and again by every load of a real chain's founding
/// genesis in a release build (`check_founding_ceremony`). A validator seated
/// later registers its key with standing of its own, since the registration
/// is billed like any write; and one that lowers its seed below the floor
/// gives up the standing it rotates with.
pub fn check_founding_validators_seed(
    validators: &[EdetGenesisEntry],
    seed_members: &[EdetGenesisSeedMember],
) -> Result<(), String> {
    let floor = edet_kernel::constants::BASE_CAPACITY * edet_state::bond::ESTABLISHED_FRACTION;
    for v in validators.iter().filter(|v| v.voting_power > 0) {
        let seed = seed_members
            .iter()
            .find(|u| u.address == v.address)
            .map(|u| u.seed)
            .unwrap_or(0.0);
        if seed < floor {
            return Err(format!(
                "validator {} has voting power and declares a seed of {seed}: a founding validator must also \
                 be a founding seed member declaring at least {floor} (--seed-member {}:SEED). Its consensus key \
                 is rotated by a priced write, and a founder the seed reaches nowhere holds nothing to pay for it — \
                 a compromised key could only be removed by a two-thirds vote",
                v.address.0, v.address.0
            ));
        }
    }
    Ok(())
}
