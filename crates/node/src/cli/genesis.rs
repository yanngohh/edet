//! The `genesis` command: `init` authors a genesis file for a new chain and `recover`
//! founds a new chain from a halted one. Without the `malachite` feature it is a stub that
//! says what to build.

use edet_node::say;
#[cfg(feature = "malachite")]
use edet_state::State;

#[cfg(feature = "malachite")]
use super::{arg, parse_pubkey_hex};

/// Author a real `genesis.json` — the one place a chain-id/validator-set
/// is supposed to come from OUTSIDE this crate's dev harnesses. Everything
/// this command validates (address order, key shape, dedup, dev-key
/// tripwire) `EdetApp::start`/`genesis_state` will ALSO check at boot — this
/// command exists so the ceremony catches a mistake immediately, at
/// authoring time, with a file open and an operator still at the keyboard,
/// rather than as a cryptic refusal weeks later on a validator no one
/// remembers configuring.
///
/// # The founding ceremony
///
/// Two independent things are agreed at a founding, and they are not the same
/// set and need not overlap: **who orders transactions** (the validators) and
/// **where credit comes from** (the founding seed members). Being a seed
/// member is an economic position rather than an operational one — a seed member
/// need not run a validator, and a validator need not be a seed member.
///
/// **Validator keys.** Each operator generates their own Ed25519 keypair
/// OFFLINE; whoever controls that secret controls that validator's vote.
/// Operators record their intended address and public key and nothing else —
/// never the secret, never `priv_validator_key.json`. Public keys are collected
/// and cross-checked out of band, because a misassigned index misassigns every
/// later validator's identity. That is what the ordering, duplicate, hex,
/// zero-power and dev-key checks below are for.
///
/// **The founding seed members** are the more consequential half, because that
/// is where the community's credit comes from and where nearly all of it will
/// still come from later. Each declared seed is an accepted liability: if the
/// members it backs fail, that much of the loss is the seed member's, inherited
/// as debtor. It should name nobody it does not honestly describe and no amount
/// anybody cannot bear. A community may choose to seed NOTHING and it
/// will work — every obligation is uncovered and borne bilaterally, an ordinary
/// mutual-credit network — but it can never leave that state: with no
/// seed member, settled trade writes no stake, every capacity stays at zero,
/// and the largest declarable seed stays at zero, because a declaration is
/// capped by a capacity that is capped by there being no seed member. The genesis
/// seed is not a default; it is the only seed. How to size it is in the
/// paper ("Sizing the founding seed"): peak simultaneous covered credit,
/// never annual volume.
///
/// # Assembly and first boot
///
/// ```text
/// edet-node genesis init \
///   --chain-id <real-chain-id, NOT starting with "edet-dev"> \
///   --out genesis.json \
///   --validator 0:<pubkey_hex>:<power> \
///   --validator 1:<pubkey_hex>:<power> \
///   ...
/// ```
///
/// The coordinator role is disposable. Hand `genesis.json` to the operators
/// privately (it carries the state-root salt) and publish its `sha256sum`;
/// every operator independently recomputes the hash and confirms it byte for
/// byte before installing the file. A genesis file differing by one byte means
/// those nodes are on different chains and will never agree on anything.
///
/// Before first boot, confirm each data directory is empty and that your own
/// `priv_validator_key.json` public key matches your assigned slot. After first
/// boot, **do not transact until the epoch has caught up to wall-clock** — a
/// fresh chain expires transactions until it does.
#[cfg(feature = "malachite")]
pub(crate) fn genesis_cmd(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    use edet_node::engine_node::{is_dev_key, EdetGenesis, EdetGenesisEntry, EdetGenesisSeedMember};

    match args.first().map(String::as_str) {
        Some("init") => {
            let rest = &args[1..];
            let chain_id = arg(rest, "--chain-id").ok_or("genesis init needs --chain-id ID")?.to_string();
            let out = arg(rest, "--out").ok_or("genesis init needs --out FILE")?;
            let dev = rest.iter().any(|a| a == "--dev");

            if chain_id.is_empty() {
                return Err("--chain-id must not be empty".into());
            }
            edet_node::attest::declarable_chain_id(&chain_id).map_err(|e| format!("genesis init: {e}"))?;
            if chain_id.starts_with("edet-dev") && !dev {
                return Err(format!(
                    "chain-id \"{chain_id}\" starts with the reserved harness prefix \"edet-dev\" — pass --dev if this really is a throwaway dev/test chain, or pick a real chain id"
                )
                .into());
            }
            // `--dev` is the harness chain, exactly, and nothing else. The
            // boot gate that grants dev concessions — the published salt
            // fallback and the dev-key tripwire — tests `chain_id ==
            // DEV_CHAIN_ID`, not a prefix, because a prefix let plausible real
            // names like `edet-development-fund` silently inherit both. So a
            // `--dev` genesis on any other id writes a file that refuses to
            // boot: dev keys on a chain the gate calls real. Refused here,
            // where the message can say why, rather than at first start.
            if dev && chain_id != edet_node::block::DEV_CHAIN_ID {
                return Err(format!(
                    "--dev writes a harness genesis, which only chain-id \"{}\" may boot (the gate is exact, not a prefix) — drop --dev for a real chain id, or use \"{}\"",
                    edet_node::block::DEV_CHAIN_ID,
                    edet_node::block::DEV_CHAIN_ID
                )
                .into());
            }

            // Collect every `--validator ADDR:MEMBERKEYHEX:CONSENSUSKEYHEX:POWER:PROOFHEX`
            // in the order given on the command line (not sorted — a caller who
            // lists them out of order gets told exactly that, the same mistake
            // `genesis_state` itself would otherwise only discover at load
            // time).
            //
            // **The consensus key is its own field, and an empty one is how a
            // founder says they run no validator.** It was the member key until
            // one key seated as both makes a validator
            // host compromise was an economic identity compromise. Naming both
            // here is what puts the decision in the ceremony, which is the only
            // place that knows which humans hold which box.
            let mut validators: Vec<EdetGenesisEntry> = Vec::new();
            let mut seen_keys: Vec<[u8; 32]> = Vec::new();
            for (spec, entry) in validator_specs(rest)? {
                let (address, public_key, consensus_key) = (entry.address.0, entry.public_key, entry.consensus_key);
                if entry.voting_power > 0 && consensus_key.is_none() {
                    return Err(format!(
                        "--validator {spec}: voting power with no consensus key. A validator whose signing key \
                         the ledger cannot name is one no certificate can be verified against — give it a \
                         consensus key, or set POWER to 0 to seat a founder who runs no validator"
                    )
                    .into());
                }

                let expected = validators.len() as u64;
                if address != expected {
                    return Err(format!(
                        "--validator {spec}: genesis addresses must run 0,1,2,... in ascending order with no gaps (expected address {expected}, got {address}) — add_genesis_member assigns member ids sequentially in this order, so a gap or reorder here would silently misassign every later validator's identity"
                    )
                    .into());
                }
                if seen_keys.contains(&public_key) {
                    return Err(format!(
                        "--validator {spec}: duplicate public key (already used by an earlier --validator)"
                    )
                    .into());
                }
                if let Some(ck) = consensus_key {
                    if seen_keys.contains(&ck) {
                        return Err(format!(
                            "--validator {spec}: this consensus key is already in use by an earlier --validator \
                             (as a member key or a consensus key). One key is one identity."
                        )
                        .into());
                    }
                }
                // Both keys, because a real network's security rests on
                // both and only one of them was checked while they were
                // the same key.
                for (what, key) in [("public key", Some(public_key)), ("consensus key", consensus_key)] {
                    if key.is_some_and(|k| is_dev_key(&k)) && !dev {
                        return Err(format!(
                            "--validator {spec}: this {what} is one of edet's own published dev keys (block::dev_secret / block::dev_consensus_secret) — it secures nothing on a real network; pass --dev only if this really is a throwaway dev/test genesis"
                        )
                        .into());
                    }
                }

                // **Every key a real chain names, its holder proved**, for this
                // member on this chain, as a registration on a running chain
                // is: without it the author could name a key its holder never
                // gave, or gave for another member. `genesis_state` below
                // checks the proof itself.
                if consensus_key.is_some() && entry.consensus_proof.is_none() && !dev {
                    return Err(format!(
                        "--validator {spec}: a consensus key with no proof of possession. Its holder proves it for \
                         this member on this chain: `edet-node malachite prove --key FILE --chain-id {chain_id} \
                         --member-key {}` (or `keygen --prove` with the same flags, for a fresh key) prints the \
                         PROOFHEX this entry carries as its fifth field, ADDR:MEMBERKEYHEX:CONSENSUSKEYHEX:POWER:PROOFHEX",
                        edet_node::block::hex32(&public_key)
                    )
                    .into());
                }

                seen_keys.push(public_key);
                seen_keys.extend(consensus_key);
                validators.push(entry);
            }

            if validators.is_empty() {
                return Err("genesis init needs at least one --validator ADDR:PUBKEYHEX:POWER".into());
            }

            // The founding seed members (§Adoption), and this is the more
            // consequential of the two lists. The validator set decides who
            // orders transactions; this one decides where the community's
            // credit comes from — and by §Standing, where nearly all of it will still
            // come from later, since admitting seed members from within
            // reallocates credit without creating any.
            let mut seed_members: Vec<EdetGenesisSeedMember> = Vec::new();
            let mut i = 0;
            while i < rest.len() {
                if rest[i] == "--seed-member" && i + 1 < rest.len() {
                    let spec = &rest[i + 1];
                    let (addr_s, seed_s) = spec
                        .split_once(':')
                        .ok_or_else(|| format!("--seed-member {spec}: expected ADDR:SEED"))?;
                    let address: u64 = addr_s
                        .parse()
                        .map_err(|_| format!("--seed-member {spec}: ADDR must be a whole number"))?;
                    let seed: f64 = seed_s
                        .parse()
                        .map_err(|_| format!("--seed-member {spec}: SEED must be a number"))?;
                    if seed <= 0.0 || !State::amount_representable(seed) {
                        return Err(format!(
                            "--seed-member {spec}: a declared seed is an accepted liability and must be positive \
                             and nameable by the ledger (at most {}); omit the flag entirely to seat a member who \
                             seeds nothing",
                            State::from_minor(edet_kernel::constants::MAX_AMOUNT_MINOR)
                        )
                        .into());
                    }
                    if !validators.iter().any(|v| v.address.0 == address) {
                        return Err(format!(
                            "--seed-member {spec}: address {address} is not one of the --validator entries. A \
                             seed member must be a member of the community it stands behind — seat them with \
                             --validator {address}:PUBKEYHEX:0 if they run no validator, since being a seed member is an \
                             economic position and running a validator is an operational one"
                        )
                        .into());
                    }
                    if seed_members.iter().any(|u| u.address.0 == address) {
                        return Err(format!("--seed-member {spec}: address {address} named twice").into());
                    }
                    seed_members
                        .push(EdetGenesisSeedMember { address: edet_node::engine_context::EdetAddress(address), seed });
                    i += 2;
                } else {
                    i += 1;
                }
            }
            // The roll as a SUM, asked here as well as at boot: a ceremony
            // seats every founder at once, and each one being inside the
            // ceiling says nothing about what they declare between them.
            edet_node::engine_node::check_seed_total(seed_members.iter().map(|u| u.seed))
                .map_err(|e| format!("genesis init: {e}"))?;
            edet_node::engine_node::check_founding_validators_seed(&validators, &seed_members)
                .map_err(|e| format!("genesis init: {e}"))?;
            // Half of the seed in one hand is said, not refused: no act passes
            // without it, more than half enacts every ordinary act alone, and
            // a community may choose it. A throwaway chain is not asked.
            if !dev {
                if let Some(said) = edet_node::engine_node::seed_concentration_warning(&seed_members) {
                    say!("{said}");
                }
            }
            if seed_members.is_empty() {
                say!("{}", edet_node::engine_node::empty_roll_warning());
            }
            if !validators.iter().any(|v| v.voting_power > 0) {
                return Err("genesis init needs at least one validator with power > 0 — an all-zero-power validator set can never reach quorum".into());
            }
            // The BFT floor, at the one moment the chain id is in hand.
            //
            // The state machine's own `MIN_VALIDATORS` is 1, because it cannot
            // tell a throwaway chain from a real one, so a real chain could be
            // FOUNDED with a single validator and the safety argument every
            // certificate rests on would be vacuous from block 1. `3f + 1`
            // tolerates `f` faults, so 4 is the smallest set that tolerates
            // one — and a set that tolerates none is a single point of failure
            // wearing a quorum.
            let powered = validators.iter().filter(|v| v.voting_power > 0).count();
            if !dev {
                edet_node::engine_node::check_validator_floor(&chain_id, powered)
                    .map_err(|e| format!("genesis init: {e}"))?;
            }
            // **No single validator holds a third of the power**, unless the
            // ceremony says so in words, and then the file records it. A
            // commit needs more than two thirds, so a validator holding a third
            // or more is a veto over every block, and over every change to the
            // set itself, whose enacting block the old set must commit: one
            // institution down, or unwilling, is a chain stopped with no remedy
            // on it.
            let allow_blocking_power = rest.iter().any(|a| a == "--allow-blocking-power");
            if !dev {
                edet_node::engine_node::check_blocking_power(
                    validators.iter().map(|v| (v.address.0, v.voting_power)),
                    allow_blocking_power,
                )
                .map_err(|e| format!("genesis init: {e}"))?;
            }

            // A fresh 32-byte state-root salt, from the OS CSPRNG
            // (the paper's §Implementation). Drawn here rather
            // than defaulted at load time so it is written into the genesis
            // file every validator receives — they must all hold the SAME
            // value or they compute different roots and the chain cannot
            // agree. A real chain must never inherit the published dev salt:
            // that would let anyone holding one inclusion proof brute-force
            // the sibling hashes travelling with it and read the records
            // next to the one being proved.
            let mut root_salt = [0u8; 32];
            getrandom::getrandom(&mut root_salt)
                .map_err(|e| format!("could not draw a state-root salt from the OS RNG: {e}"))?;

            // Two more things the ceremony decides and the state machine
            // cannot: the validator floor the ledger holds every removal path
            // to (`Params::min_validators`), and whether amounts are sealed
            // to the parties. Both written into the file, because a genesis
            // file is the ceremony's record.
            let open_amounts = rest.iter().any(|a| a == "--open-amounts");
            // The community's term: the shortest maturity and the unit a part
            // of negative debt is stamped in. `genesis_state` holds it to its
            // range.
            let term = match rest.iter().position(|a| a == "--term") {
                None => None,
                Some(i) => Some(
                    rest.get(i + 1)
                        .and_then(|v| v.parse::<u64>().ok())
                        .ok_or("--term N: the community's term, a whole number of epochs")?,
                ),
            };
            let genesis = EdetGenesis {
                validators,
                seed_members,
                chain_id: chain_id.clone(),
                root_salt: Some(root_salt),
                min_validators: Some(if dev {
                    edet_kernel::constants::MIN_VALIDATORS as u64
                } else {
                    edet_kernel::constants::MIN_VALIDATORS_REAL_CHAIN as u64
                }),
                seal_amounts: Some(if dev || open_amounts { 0.0 } else { 1.0 }),
                term,
                allow_blocking_power,
                recovery: None,
            };
            // Refused here as at every boot: a file the ceremony cannot load
            // is not written.
            let state = edet_node::engine_node::genesis_state(&genesis).map_err(|e| e.to_string())?;
            let term = term.unwrap_or(edet_kernel::constants::MIN_MATURITY_EPOCHS);
            let json = serde_json::to_string_pretty(&genesis)?;
            std::fs::write(out, json)?;
            let seed: f64 = genesis.seed_members.iter().map(|u| u.seed).sum();
            println!(
                "wrote genesis for chain \"{chain_id}\" to {out}: {} validator(s), {} seed member(s), seed {seed}",
                genesis.validators.len(),
                genesis.seed_members.len()
            );
            // The roll as the file founds it, for every founder to check
            // its own line and the whole against what step 0 agreed: the
            // file carries no founder's signature over its line.
            for line in edet_node::engine_node::founding_roll(&state) {
                println!("{line}");
            }
            // What a wallet anchors on beside the chain id (`edet_node::attest`):
            // it believes a figure when validators holding more than a third of
            // this set signed it, and it must learn the set from somewhere no
            // node chooses. Published by whoever publishes the chain id.
            let set: Vec<([u8; 32], u64)> = genesis
                .validators
                .iter()
                .filter(|v| v.voting_power > 0)
                .filter_map(|v| v.consensus_key.map(|k| (k, v.voting_power)))
                .collect();
            println!(
                "validator set fingerprint {} — publish it beside the chain id: a wallet counts validators' \
                 signatures with the set it names, and learns it from you, never from a node",
                edet_node::block::hex32(&edet_node::attest::set_fingerprint(&set))
            );
            println!("{}", edet_node::engine_node::GENESIS_FILE_PRIVATE);
            println!(
                "the community's term is {term} epochs: the shortest maturity a purchase may name, and the \
                 unit a listing runs negative debt down in. Fixed for the chain's life."
            );
            println!(
                "size the seed to PEAK SIMULTANEOUS covered credit, never annual volume — it is reserved, \
                 released and reserved again, turning over once per settlement term: about {}x a year at \
                 the {term}-epoch term. Err low.",
                365 / term
            );
            if genesis.seal_amounts == Some(1.0) {
                println!(
                    "amounts are SEALED in the views a node serves, and nowhere else: the consensus port hands \
                     every block, every amount in the clear, to whoever connects."
                );
            }
            println!("{}", edet_node::engine_node::CONSENSUS_PORT_STEP);
            Ok(())
        }
        Some("recover") => genesis_recover(&args[1..]),
        _ => Err("usage: edet-node genesis init --chain-id ID --out FILE [--dev] \
                  --validator ADDR:MEMBERKEYHEX:CONSENSUSKEYHEX:POWER:PROOFHEX ... [--seed-member ADDR:SEED ...] \
                  [--term EPOCHS] [--open-amounts] [--allow-blocking-power]\n       \
                  edet-node genesis recover --from BUNDLE --chain-id ID \
                  --validator ADDR:MEMBERKEYHEX:CONSENSUSKEYHEX:POWER[:PROOFHEX] ... [--day YYYY-MM-DD] [--assent CODE ...] \
                  [--assents FILE] [--allow-blocking-power] [--out FILE]"
            .into()),
    }
}

/// **Found a new chain from a halted one's last certified state**
/// (`edet_node::recovery`): the off-chain act a chain whose set lost a third
/// of its power needs, since no block of it can ever enact a new set.
///
/// Everything it checks, every node checks again at boot (`genesis_state`), as
/// with `genesis init`: it exists so a mistake surfaces with an operator still
/// at the keyboard. Without `--out` it prints the request the seed members
/// sign (the first line, exactly the code), where the old chain stopped, the
/// bar on the recovery's day, the new set and the roll, and with assents what
/// they carry; with `--out` it refuses below the bar or on any refused assent,
/// and otherwise writes the genesis with a fresh salt, as `genesis init` does.
#[cfg(feature = "malachite")]
fn genesis_recover(rest: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    use base64::Engine as _;
    use edet_node::attest::{parse_recovery_assent, recovery_request_code, RecoveryRequest};
    use edet_node::block::hex32;
    use edet_node::engine_node::{is_dev_key, EdetGenesis, EdetGenesisEntry, EdetRecovery, EdetRecoveryAssent};
    use edet_node::recovery;

    let from =
        arg(rest, "--from").ok_or("genesis recover needs --from BUNDLE, what `malachite export-snapshot` wrote")?;
    let chain_id = arg(rest, "--chain-id")
        .ok_or("genesis recover needs --chain-id ID, the new chain's")?
        .to_string();
    let out = arg(rest, "--out");

    let bytes = std::fs::read(from).map_err(|e| format!("{from}: {e}"))?;
    let bundle = edet_node::engine_malachite::SnapshotBundle::decode(&bytes).map_err(|e| format!("{from}: {e}"))?;
    let certified = edet_node::engine_malachite::certified_state(&bundle).map_err(|e| format!("{from}: {e}"))?;
    let old = certified.state.chain_id.clone();
    recovery::check_chain_id(&chain_id, &old).map_err(|e| format!("genesis recover: {e}"))?;
    edet_node::attest::declarable_chain_id(&chain_id).map_err(|e| format!("genesis recover: {e}"))?;

    // The new set: existing members, each by one of its member keys, with the
    // consensus key it votes with and its power. A recovered chain is a real
    // chain, so a published dev key is refused as `genesis init` refuses one.
    let mut entries: Vec<EdetGenesisEntry> = Vec::new();
    for (spec, entry) in validator_specs(rest)? {
        for (what, key) in [("member key", Some(entry.public_key)), ("consensus key", entry.consensus_key)] {
            if key.is_some_and(|k| is_dev_key(&k)) {
                return Err(format!(
                    "--validator {spec}: this {what} is one of edet's own published dev keys \
                     (block::dev_secret / block::dev_consensus_secret): it secures nothing, and a recovered chain is \
                     never the harness chain"
                )
                .into());
            }
        }
        entries.push(entry);
    }
    if entries.is_empty() {
        return Err("genesis recover needs the new set: a --validator ADDR:MEMBERKEYHEX:CONSENSUSKEYHEX:POWER for \
                    each validator, an existing member named by one of its member keys"
            .into());
    }
    let validators =
        recovery::resolve_validators(&certified.state, &entries).map_err(|e| format!("genesis recover: {e}"))?;
    // **No validator holds a third of the power**, unless the author says so
    // in words, as at a founding, and then the file records it: a third is a
    // veto over every block and every change to the set, which is the halt
    // this recovery is the way off.
    let allow_blocking_power = rest.iter().any(|a| a == "--allow-blocking-power");
    edet_node::engine_node::check_blocking_power(validators.iter().map(|(&id, &p)| (id, p)), allow_blocking_power)
        .map_err(|e| format!("genesis recover: {e}"))?;
    // **Every validator of the new set, its key's holder proved**, for the
    // member's address on the NEW chain: a key the ledger does not hold is the
    // consent to the row it is registered on, and one the ledger already holds
    // is the consent to a chain its operator may never have heard of.
    if let Some(unproved) = recovery::unproved_keys(&certified.state, &entries).into_iter().next() {
        let address = unproved
            .address
            .map_or_else(|| "ADDR".to_string(), |a| a.iter().map(|b| format!("{b:02x}")).collect());
        let which = if unproved.held {
            "brings the consensus key the ledger already holds for it, with no proof of possession for the new \
             chain: a re-founding names a validator only where its operator agreed to this chain"
        } else {
            "brings a consensus key the ledger does not hold for it, with no proof of possession"
        };
        return Err(format!(
            "genesis recover: validator {} {which}. Its holder proves it for the new chain: `edet-node malachite \
             prove --key FILE --chain-id {chain_id} --member {address}` prints the PROOFHEX its --validator entry \
             carries as its fifth field",
            unproved.id
        )
        .into());
    }
    let mut probe = certified.state.clone();
    recovery::set_consensus_keys(&mut probe, &entries, &chain_id).map_err(|e| format!("genesis recover: {e}"))?;
    probe.validators = validators;
    edet_node::engine_context::EdetValidatorSet::from_state(&probe)
        .map_err(|e| format!("genesis recover: the new validator set will not build: {e}"))?;

    // The day the recovery is dated: never before the halt, which is what
    // binds; a day after this machine's clock is said, not refused.
    let today = recovery::today();
    let day = match arg(rest, "--day") {
        Some(date) => recovery::day_of_date(date).ok_or_else(|| format!("--day {date}: a UTC date, YYYY-MM-DD"))?,
        None => today,
    };
    recovery::check_day(day, certified.halt_day).map_err(|e| format!("genesis recover: {e}"))?;
    if day > today {
        say!(
            "WARNING: the recovery is dated day {day} ({}), after today, day {today} ({}). Nothing reads a clock to \
             check it: what binds is the floor, the halt day {} ({}), which this day is not before. A member's \
             wallet refuses to sign a day in its future, so only a wallet whose clock reaches it assents.",
            recovery::date_of_day(day),
            recovery::date_of_day(today),
            certified.halt_day,
            recovery::date_of_day(certified.halt_day)
        );
    }
    let request = RecoveryRequest {
        from_chain_id: old.clone(),
        height: certified.height,
        app_hash: certified.app_hash,
        to_chain_id: chain_id.clone(),
        fingerprint: recovery::set_fingerprint(&entries),
        set: recovery::set_of(&entries),
        day,
    };
    println!("{}", recovery_request_code(&request));

    // The assents, each verified on its own so every refusal is named.
    let mut codes: Vec<String> = rest
        .iter()
        .enumerate()
        .filter(|(_, a)| *a == "--assent")
        .filter_map(|(i, _)| rest.get(i + 1).cloned())
        .collect();
    if let Some(file) = arg(rest, "--assents") {
        let listed = std::fs::read_to_string(file).map_err(|e| format!("--assents {file}: {e}"))?;
        codes.extend(listed.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from));
    }
    let mut assents: Vec<EdetRecoveryAssent> = Vec::new();
    let mut assenters = std::collections::BTreeSet::new();
    let mut refused: Vec<String> = Vec::new();
    for code in &codes {
        let Some(a) = parse_recovery_assent(code) else {
            refused.push(format!("{code} is not a recovery assent code"));
            continue;
        };
        if a.to_chain_id != chain_id {
            refused.push(format!(
                "member {}'s assent founds chain \"{}\", and this recovery founds \"{chain_id}\"",
                a.member, a.to_chain_id
            ));
            continue;
        }
        if assenters.contains(&a.member) {
            refused.push(format!("member {} assents twice: one member is one assent", a.member));
            continue;
        }
        let assent = EdetRecoveryAssent { member: a.member, key: a.key, signature: a.signature.to_vec() };
        match recovery::verify_assent(&certified.state, &request, &assent) {
            Ok(id) => {
                assenters.insert(id);
                assents.push(assent);
            }
            Err(why) => refused.push(why),
        }
    }

    let q = recovery::quorum(&certified.state, &assenters, day, certified.halt_day);
    println!(
        "the bundle certifies chain \"{old}\" to height {} (app hash {}), its last block dated day {} ({}): the \
         halt day the recovery is dated from",
        certified.height,
        hex32(&certified.app_hash),
        certified.halt_day,
        recovery::date_of_day(certified.halt_day)
    );
    println!(
        "the exporter's head stood at height {} when it wrote the bundle, which certifies height {}",
        bundle.head, certified.height
    );
    if bundle.head > certified.height {
        say!(
            "WARNING: the exporter held blocks up to height {} and the bundle certifies only height {}: the state it \
             copies is one the chain had moved past. Export again from a home that holds the certificates, or the \
             blocks above {} are not in the new chain.",
            bundle.head,
            certified.height,
            certified.height
        );
    }
    println!(
        "the recovery is dated day {day} ({}): {} day(s) of standstill, {} whole term(s) of {}",
        recovery::date_of_day(day),
        q.standstill_days,
        q.standstill_days / q.term.max(1),
        q.term
    );
    println!("the bar on that day: {}", q.bar_words());
    println!("the new validator set, fingerprint {}:", hex32(&request.fingerprint));
    let qr = edet_node::attest::RECOVERY_QR_VALIDATORS;
    println!(
        "the request carries the set, {} validator(s): {}",
        request.set.len(),
        if request.set.len() <= qr {
            format!(
                "it travels as one QR code a member's wallet scans (drawn at error-correction level L, `qrencode -l \
                 L`; a request of up to {qr} validators does), or pasted"
            )
        } else {
            format!(
                "more than the {qr} a QR code a member's wallet scans carries, so the seed members paste it into the \
                 wallet; it is never split"
            )
        }
    );
    for entry in &entries {
        let id = entry.address.0;
        let registered = certified.state.members.get(&id).and_then(|m| m.consensus_key);
        let key = entry.consensus_key.map(|k| hex32(&k)).unwrap_or_default();
        println!(
            "  member {id}, power {}: {}",
            entry.voting_power,
            if registered == entry.consensus_key {
                format!("keeps its consensus key {key}")
            } else {
                format!("registers consensus key {key}")
            }
        );
    }
    println!("the roll at height {}, as the chain counts a vote:", certified.height);
    for r in recovery::roll(&certified.state, &assenters) {
        println!(
            "  member {}: declared {}, counts {}{}{}{}",
            r.member,
            State::from_minor(r.declared),
            State::from_minor(r.counts),
            if r.lapsed { ", its vote lapsed for silence" } else { "" },
            if r.suspended { ", suspended" } else { "" },
            if r.assented { ", assented" } else { "" }
        );
    }
    for why in &refused {
        println!("assent refused: {why}");
    }
    if !codes.is_empty() {
        println!("{}", q.verdict());
    }

    let Some(out) = out else { return Ok(()) };
    if let Some(why) = refused.first() {
        return Err(format!("genesis recover: an assent is refused: {why}").into());
    }
    if !q.met {
        return Err(format!("genesis recover: {}", q.verdict()).into());
    }
    // A fresh salt, as at a founding: the new chain's roots are its own.
    let mut root_salt = [0u8; 32];
    getrandom::getrandom(&mut root_salt)
        .map_err(|e| format!("could not draw a state-root salt from the OS RNG: {e}"))?;
    let genesis = EdetGenesis {
        validators: entries,
        seed_members: Vec::new(),
        chain_id: chain_id.clone(),
        root_salt: Some(root_salt),
        min_validators: None,
        seal_amounts: None,
        term: None,
        allow_blocking_power,
        recovery: Some(EdetRecovery {
            from_chain_id: old.clone(),
            height: certified.height,
            app_hash: certified.app_hash,
            day,
            bundle: base64::engine::general_purpose::STANDARD.encode(&bytes),
            assents,
        }),
    };
    // Refused here as at every boot: a file no node could load is not written.
    let state = edet_node::engine_node::genesis_state(&genesis).map_err(|e| format!("genesis recover: {e}"))?;
    std::fs::write(out, serde_json::to_string_pretty(&genesis)?)?;
    println!(
        "wrote the recovered genesis for chain \"{chain_id}\" to {out}: the state of \"{old}\" at height {} copied \
         whole, under {} validator(s)",
        certified.height,
        genesis.validators.len()
    );
    println!(
        "validator set fingerprint {} — publish it beside the chain id: a wallet counts validators' signatures with \
         the set it names, and learns it from you, never from a node",
        hex32(&request.fingerprint)
    );
    println!(
        "{} A recovered one carries the whole ledger as well, every member's exact figures: it is as confidential \
         as a snapshot.",
        edet_node::engine_node::GENESIS_FILE_PRIVATE
    );
    if state.params.seal_amounts >= 1.0 {
        println!(
            "amounts are SEALED in the views a node serves, and nowhere else: the consensus port hands every block, \
             every amount in the clear, to whoever connects."
        );
    }
    println!("{}", edet_node::engine_node::CONSENSUS_PORT_STEP);
    Ok(())
}

/// Every `--validator ADDR:MEMBERKEYHEX:CONSENSUSKEYHEX:POWER[:PROOFHEX]`, in the order
/// given and beside the text it was read from: the syntax `genesis init` and
/// `genesis recover` share. An empty CONSENSUSKEYHEX names no consensus key,
/// and one key in both fields is refused here; what each command asks of the
/// entries is its own.
#[cfg(feature = "malachite")]
fn validator_specs(rest: &[String]) -> Result<Vec<(String, edet_node::engine_node::EdetGenesisEntry)>, String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        if rest[i] != "--validator" {
            i += 1;
            continue;
        }
        let spec = rest
            .get(i + 1)
            .ok_or("--validator needs an ADDR:MEMBERKEYHEX:CONSENSUSKEYHEX:POWER:PROOFHEX argument")?;
        let parts: Vec<&str> = spec.split(':').collect();
        if !(4..=5).contains(&parts.len()) {
            return Err(format!(
                "--validator {spec}: expected ADDR:MEMBERKEYHEX:CONSENSUSKEYHEX:POWER:PROOFHEX (leave \
                 CONSENSUSKEYHEX and PROOFHEX empty for a founder who runs no validator)"
            ));
        }
        let address: u64 = parts[0]
            .parse()
            .map_err(|_| format!("--validator {spec}: {} is not a valid address", parts[0]))?;
        let public_key = parse_pubkey_hex(parts[1]).map_err(|e| format!("--validator {spec}: {e}"))?;
        let consensus_key = match parts[2] {
            "" => None,
            hex => Some(parse_pubkey_hex(hex).map_err(|e| format!("--validator {spec}: consensus key: {e}"))?),
        };
        let voting_power: u64 = parts[3]
            .parse()
            .map_err(|_| format!("--validator {spec}: {} is not a valid power", parts[3]))?;
        if consensus_key == Some(public_key) {
            return Err(format!(
                "--validator {spec}: the member key and the consensus key are the same key. The consensus key \
                 lives unencrypted on a host that answers the internet and signs a vote a second; the member key \
                 signs Sale and DeclareSeed. Generate two."
            ));
        }
        let consensus_proof = match parts.get(4) {
            None | Some(&"") => None,
            Some(hex) => {
                Some(edet_node::engine_node::parse_proof_hex(hex).map_err(|e| format!("--validator {spec}: {e}"))?)
            }
        };
        if consensus_proof.is_some() && consensus_key.is_none() {
            return Err(format!(
                "--validator {spec}: a proof of possession with no consensus key: a proof is for a key"
            ));
        }
        out.push((
            spec.clone(),
            edet_node::engine_node::EdetGenesisEntry {
                address: edet_node::engine_context::EdetAddress(address),
                public_key,
                consensus_key,
                voting_power,
                consensus_proof,
            },
        ));
        i += 2;
    }
    Ok(out)
}

/// **Whom a proof of possession is for**: `--member ADDR`, the member's
/// address as the wallet shows it, or `--member-key HEX`, the member key a
/// genesis entry names, whose address on `chain_id` is derived from it
/// (`State::address_of`), as a founder's is before the chain exists.
#[cfg(feature = "malachite")]
pub(super) fn proof_subject(rest: &[String], chain_id: &str, cmd: &str) -> Result<[u8; 20], String> {
    match (arg(rest, "--member"), arg(rest, "--member-key")) {
        (Some(member), None) => edet_node::engine_node::parse_member_address(member).ok_or_else(|| {
            "--member is the member's address as the wallet shows it: 40 hex digits, with or without 0x".to_string()
        }),
        (None, Some(key)) => {
            let key = parse_pubkey_hex(key).map_err(|e| format!("--member-key: {e}"))?;
            Ok(State::address_of(chain_id, &key))
        }
        _ => Err(format!(
            "{cmd} needs one of --member ADDR (the member's address as the wallet shows it) or --member-key HEX \
             (the member key a genesis entry names, for a founder whose chain does not exist yet)"
        )),
    }
}

#[cfg(not(feature = "malachite"))]
pub(crate) fn genesis_cmd(_args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    say!("`genesis` needs the engine feature: cargo run -p edet-node --features malachite -- genesis ...");
    std::process::exit(2);
}
