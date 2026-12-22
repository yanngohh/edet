//! The node-run command and the `testnet`, `seed-tx` and `upgrade` steps around it. Without
//! the `malachite` feature it is a stub that says what to build.

use edet_node::say;
#[cfg(feature = "malachite")]
use edet_state::types::Party;

#[cfg(feature = "malachite")]
use super::arg;
#[cfg(feature = "malachite")]
use super::genesis::proof_subject;

#[cfg(feature = "malachite")]
pub(crate) fn malachite(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    use edet_node::block::{dev_secret, sign_tx};
    use edet_node::engine_node::{write_seed_tx, write_testnet, ClientApi, EdetApp};
    use edet_state::tx::Tx;

    match args.first().map(String::as_str) {
        Some("testnet") => {
            let rest = &args[1..];
            let home = arg(rest, "--home").ok_or("malachite testnet needs --home DIR")?;
            let nodes: usize = arg(rest, "--nodes").unwrap_or("1").parse()?;
            let fingerprint = write_testnet(std::path::Path::new(home), nodes)?;
            println!("wrote {nodes} node home(s) under {home}");
            // What a wallet of this chain is declared beside its chain id
            // (`EDET_VALSET`), as `genesis init` prints it for a real chain.
            println!("validator set fingerprint {}", edet_node::block::hex32(&fingerprint));
            Ok(())
        }
        Some("seed-tx") => {
            let rest = &args[1..];
            let home = arg(rest, "--home").ok_or("malachite seed-tx needs --home DIR")?;
            let nodes: usize = arg(rest, "--nodes").ok_or("malachite seed-tx needs --nodes N")?.parse()?;
            let debtor: u8 = arg(rest, "--debtor").unwrap_or("0").parse()?;
            let creditor: u8 = arg(rest, "--creditor").unwrap_or("1").parse()?;
            let amount: f64 = arg(rest, "--amount").unwrap_or("10").parse()?;
            let tx = Tx::Sale {
                seller: Party::Member(creditor as u64),
                buyer: Party::Member(debtor as u64),
                amount,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            };
            // The malachite engine runs on real wall-clock time (`EdetApp::
            // start`'s `time_source`), so by the time this seed tx is
            // applied the genesis's epoch 0 has already advanced to
            // `epoch_at(real_unix_secs)`, a fresh chain having paused no day
            // (`State::pauses`) — a small fixed `not_after_epoch`
            // like 30 would already be expired. Anchor the window to NOW,
            // at the widest legal margin (`MAX_TX_LIFETIME_EPOCHS`), which
            // comfortably covers the seconds/minutes between writing this
            // file and the node actually proposing it.
            let now_secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let not_after_epoch =
                edet_kernel::constants::epoch_at(now_secs) + edet_kernel::constants::MAX_TX_LIFETIME_EPOCHS;
            let stx = sign_tx(
                edet_node::block::DEV_CHAIN_ID,
                tx,
                edet_node::block::counter_nonce(0),
                not_after_epoch,
                &[dev_secret(debtor), dev_secret(creditor)],
            )
            .map_err(|e| format!("failed to sign the seed tx: {e}"))?;
            write_seed_tx(std::path::Path::new(home), nodes, &stx)?;
            println!("wrote a signed Sale({creditor} -> {debtor}, {amount}) as seed_tx.json for {nodes} node(s) under {home}");
            Ok(())
        }
        // The founding ceremony's node side. Every operator runs `keygen` and
        // sends the hex to the genesis author; the author runs `genesis init`
        // and sends the file back; every operator runs `init`. Nothing is
        // hand-written, which is what the ceremony had before these two: a
        // `config.toml` and a `priv_validator_key.json` per operator, copied
        // from a testnet home that names published dev keys and 127.0.0.1.
        Some("keygen") => {
            let rest = &args[1..];
            let out = arg(rest, "--out").ok_or("malachite keygen needs --out FILE")?;
            // The proof's arguments are read before a key is minted, so a
            // mistyped address leaves no key file behind.
            let proving = if rest.iter().any(|a| a == "--prove") {
                let chain_id = arg(rest, "--chain-id").ok_or("malachite keygen --prove needs --chain-id ID")?;
                Some((chain_id, proof_subject(rest, chain_id, "malachite keygen --prove")?))
            } else {
                None
            };
            let (public, proof) = match proving {
                Some((chain_id, address)) => {
                    let (public, proof) =
                        edet_node::engine_node::keygen_proving(std::path::Path::new(out), chain_id, &address)?;
                    (public, Some(proof))
                }
                None => (edet_node::engine_node::keygen(std::path::Path::new(out))?, None),
            };
            let peer_id = edet_node::engine_node::peer_id_of_public(&public)?;
            println!("wrote a fresh consensus key to {out} (mode 0600). The private half is not printed.");
            println!("{}", edet_node::block::hex32(&public));
            println!(
                "hand this hex to the genesis author as the CONSENSUSKEYHEX field of your --validator entry, or \
                 on a running chain register it from your wallet. It is NOT your member key: that one signs \
                 Sale and DeclareSeed and never goes on a server."
            );
            println!("{peer_id}");
            println!(
                "and this peer id to the operators who will list you: their --peers entry for this validator ends \
                 in /p2p/{peer_id}. A pair of validators keeps one connection, dialed by the lower peer id."
            );
            if let Some(proof) = proof {
                println!("{}", proof.iter().map(|b| format!("{b:02x}")).collect::<String>());
                println!(
                    "and this is the key's proof of possession for that member on that chain: paste it beside \
                     the key in the wallet. A registration without it is refused, so a key published first cannot \
                     be registered by anybody else. It is for this member on this chain alone."
                );
            }
            Ok(())
        }
        // A key minted before its chain id or its member's address was known
        // (the genesis author's hex was asked for first) proves itself here.
        Some("prove") => {
            let rest = &args[1..];
            let key = arg(rest, "--key").ok_or("malachite prove needs --key FILE, the consensus key file")?;
            let chain_id = arg(rest, "--chain-id").ok_or("malachite prove needs --chain-id ID")?;
            let address = proof_subject(rest, chain_id, "malachite prove")?;
            let (public, proof) =
                edet_node::engine_node::prove_key_file(std::path::Path::new(key), chain_id, &address)?;
            println!("{}", edet_node::block::hex32(&public));
            println!("{}", proof.iter().map(|b| format!("{b:02x}")).collect::<String>());
            println!(
                "the key above and its proof of possession for member address {} on chain \"{chain_id}\": the \
                 fifth field of a --validator entry (ADDR:MEMBERKEYHEX:CONSENSUSKEYHEX:POWER:PROOFHEX), or what a \
                 registration from the wallet carries beside the key. It is for this member on this chain alone.",
                address.iter().map(|b| format!("{b:02x}")).collect::<String>()
            );
            Ok(())
        }
        Some("init") => {
            let rest = &args[1..];
            let home = arg(rest, "--home").ok_or("malachite init needs --home DIR")?;
            let genesis = arg(rest, "--genesis").ok_or("malachite init needs --genesis FILE")?;
            let key = arg(rest, "--key").ok_or("malachite init needs --key FILE")?;
            let listen = arg(rest, "--listen").ok_or(
                "malachite init needs --listen MULTIADDR, e.g. /ip4/0.0.0.0/tcp/26600 — the interface this \
                 validator binds, reachable by the validator set alone on every chain, sealed or open: a peer \
                 that completes the handshake and withholds its identity is not refused",
            )?;
            let peers: Vec<String> = arg(rest, "--peers")
                .unwrap_or("")
                .split(',')
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect();
            let metrics_port: usize = match arg(rest, "--metrics-port") {
                None => 29500,
                Some(raw) => usize::from(edet_node::engine_node::parse_metrics_port(raw)?),
            };
            let member: Option<u64> = arg(rest, "--member").map(str::parse).transpose()?;
            let state = edet_node::engine_node::init_home(
                std::path::Path::new(home),
                std::path::Path::new(genesis),
                std::path::Path::new(key),
                listen,
                &peers,
                arg(rest, "--moniker"),
                metrics_port,
                rest.iter().any(|a| a == "--dev"),
                member,
            )?;
            println!(
                "wrote {home}/config/{{config.toml,genesis.json,priv_validator_key.json}} — listening on {listen}, \
                 {} peer(s), discovery off",
                peers.len()
            );
            // **What this home will found, for its founder to read** before
            // it starts: the file carries no founder's signature over its
            // line, so the roll, the powers, the term, the floor and the
            // sealing are checked here against what step 0 agreed, or nowhere.
            println!("chain \"{}\", as this genesis founds it:", state.chain_id);
            for line in edet_node::engine_node::founding_roll(&state) {
                println!("{line}");
            }
            println!(
                "check your own line and the whole roll against what the founders agreed; stop on any line \
                 nobody agreed"
            );
            println!("run it with the RELEASE build: `just node-release` then `target/release/edet-node malachite --home {home}`");
            println!("{}", edet_node::engine_node::CONSENSUS_PORT_STEP);
            Ok(())
        }
        Some("add-peer") => {
            let rest = &args[1..];
            let home = arg(rest, "--home").ok_or("malachite add-peer needs --home DIR")?;
            let peer = arg(rest, "--peer").ok_or("malachite add-peer needs --peer MULTIADDR/p2p/PEERID")?;
            edet_node::engine_node::add_peer(std::path::Path::new(home), peer)?;
            println!(
                "added {peer} to {home}/config/config.toml. The node reads it at its next start; the lower peer id \
                 of the pair dials"
            );
            Ok(())
        }
        // The way back for a node below every peer's history floor. Value
        // sync serves what its peers still hold; past their
        // `--prune-margin-blocks` nobody holds it, and an operator carries the
        // state instead.
        Some("export-snapshot") => {
            let rest = &args[1..];
            let home = arg(rest, "--home").ok_or("malachite export-snapshot needs --home DIR")?;
            let out = arg(rest, "--out").ok_or("malachite export-snapshot needs --out FILE")?;
            let (height, top) =
                edet_node::engine_malachite::export_snapshot(std::path::Path::new(home), std::path::Path::new(out))?;
            println!(
                "wrote the snapshot at height {height} to {out}, with the {} certified block(s) above it: the file \
                 certifies the state at height {top}",
                top - height
            );
            Ok(())
        }
        Some("import-snapshot") => {
            let rest = &args[1..];
            let home = arg(rest, "--home").ok_or("malachite import-snapshot needs --home DIR")?;
            let from = arg(rest, "--from").ok_or("malachite import-snapshot needs --from FILE")?;
            let height =
                edet_node::engine_malachite::import_snapshot(std::path::Path::new(home), std::path::Path::new(from))?;
            println!("installed the snapshot at height {height}; this node will start there and sync forward");
            println!(
                "what was checked: the state is a legal state of THIS chain and its commitment is what a certified \
                 block claims. WHERE THE FILE CAME FROM is yours to vouch for."
            );
            Ok(())
        }
        // The second step of a coordinated upgrade: every validator stopped
        // at one height by `--halt-at`, each home stamped by the new build.
        Some("upgrade") => {
            let rest = &args[1..];
            let home = arg(rest, "--home").ok_or("malachite upgrade needs --home DIR")?;
            let up = edet_node::engine_malachite::upgrade_home(std::path::Path::new(home))?;
            if let Some((shape, kept)) = &up.converted {
                println!(
                    "converted the state at height {} from the shape of protocol {shape} to that of protocol {}; the \
                     snapshot it held is kept as {}, for a build of protocol {shape} to start this home from if the \
                     set goes back (doc/runbook.md)",
                    up.height,
                    edet_state::codec::STATE_SHAPE_STAMP,
                    kept.display()
                );
            }
            if up.replayed > 0 {
                println!(
                    "replayed {} block(s) above the last snapshot under this build's rules: every one but the last \
                     was held to the commitment the block after it claims. A home stopped by --halt-at replays \
                     nothing.",
                    up.replayed
                );
            }
            println!(
                "stamped {home} with protocol {} at height {}; the state's commitment there is {}, the same on every \
                 validator; start it without --halt-at once every validator is stamped",
                up.protocol,
                up.height,
                edet_node::block::hex32(&up.app_hash)
            );
            Ok(())
        }
        // A value the set locked, carried to a validator that cannot vote for
        // it (doc/runbook.md, "Clocks"): exported beside a running node that
        // holds it, adopted into the stopped one that does not.
        Some("export-undecided") => {
            let rest = &args[1..];
            let home = arg(rest, "--home").ok_or("malachite export-undecided needs --home DIR")?;
            let out = arg(rest, "--out").ok_or("malachite export-undecided needs --out FILE")?;
            let done =
                edet_node::engine_malachite::export_undecided(std::path::Path::new(home), std::path::Path::new(out))?;
            for line in &done.unread {
                println!("an entry of the consensus log did not read: {line}");
            }
            for (id, backing) in &done.carried {
                println!("carried value {id} for height {}: {}", done.height, backing.said());
            }
            for line in &done.left {
                println!("not carried: {line}");
            }
            println!(
                "wrote {} value(s) for height {} to {out}. Stop the validator that cannot take the height, run \
                 `edet-node malachite adopt-undecided --home DIR --from {out}` there, and start it",
                done.carried.len(),
                done.height
            );
            println!(
                "what was checked here, against this home's ledger at height {}: each block is the block for \
                 height {}, its amounts finite, and it passes the screen a vote asks but its age; more than two \
                 thirds of the set this ledger names for the height prevoted it (or precommitted it). The \
                 adopting validator checks all of it again against its own ledger.",
                done.height - 1,
                done.height
            );
            Ok(())
        }
        Some("adopt-undecided") => {
            let rest = &args[1..];
            let home = arg(rest, "--home").ok_or("malachite adopt-undecided needs --home DIR")?;
            let from = arg(rest, "--from").map(std::path::Path::new);
            let done = edet_node::engine_malachite::adopt_undecided(std::path::Path::new(home), from)?;
            for (id, backing) in &done.adopted {
                println!("adopted value {id} for height {}: {}", done.height, backing.said());
            }
            for line in &done.refused {
                println!("not adopted: {line}");
            }
            if done.kept > 0 {
                println!("kept the {} value(s) this home already held for height {}", done.kept, done.height);
            }
            println!(
                "what was checked: this home is stopped and stamped with protocol {}; the {} names this chain and \
                 the height this home is deciding, {}; each block is its canonical encoding, its amounts finite, \
                 and it passes this node's screen against its ledger at height {} but for its age (the app hash, \
                 the time, the signatures, the validity); more than two thirds of the set this ledger names for \
                 height {} prevoted it (or precommitted it), the bar this node's vote keeper holds a polka to",
                edet_state::codec::PROTOCOL_VERSION,
                if from.is_some() { "file" } else { "consensus log" },
                done.height,
                done.tip,
                done.height
            );
            println!("start the node: it votes for a value it holds without asking its age");
            Ok(())
        }
        // A consensus log that failed, moved aside once an honest validator
        // has committed the height it was deciding (doc/runbook.md, section 4).
        Some("log-aside") => {
            let rest = &args[1..];
            let home = arg(rest, "--home").ok_or("malachite log-aside needs --home DIR")?;
            let peers: Vec<String> = arg(rest, "--peer")
                .ok_or("malachite log-aside needs --peer URL[,URL...], the client URLs of the other validators")?
                .split(',')
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect();
            let done = edet_node::engine_malachite::log_aside(std::path::Path::new(home), &peers)?;
            for line in &done.tally.lines {
                println!("{line}");
            }
            println!(
                "validators holding {} of {} power attest a head at or past height {}: more than a third, so an \
                 honest validator has committed it",
                done.tally.counted, done.tally.total, done.height
            );
            println!(
                "moved {home}/wal/consensus.wal aside to {}; nothing was deleted. Start the node: it takes height {} \
                 by sync",
                done.moved_to.display(),
                done.height
            );
            Ok(())
        }
        _ => {
            // Fail closed: an operator who started the node with a token
            // believes /p2p/ is guarded by it, and must learn it is not.
            if args.iter().any(|a| a == "--cluster-token" || a.starts_with("--cluster-token=")) {
                return Err("--cluster-token is gone: /p2p/ is admitted by the validators' signatures, each post \
                            signed with its sender's consensus key; drop the flag"
                    .into());
            }
            let home = arg(args, "--home")
                .ok_or("malachite needs --home DIR (or `malachite testnet --home DIR --nodes N` first)")?;
            let mut home_dir = std::path::PathBuf::from(home);
            if let Some(idx) = arg(args, "--index") {
                home_dir = home_dir.join(idx);
            }

            // The browser-client HTTP API, opt-in: without `--client-port` this
            // stays a pure consensus process (what the cluster harness
            // runs), observable only through `status.json`.
            let client = match arg(args, "--client-port") {
                None => None,
                Some(p) => {
                    let bind_all = args.iter().any(|a| a == "--bind-all");
                    // The whole client API goes onto every interface. What
                    // guards it is signatures, never the bind: a member's reads
                    // and submissions are signed and sealed, and a `/p2p/*`
                    // post is admitted only under a validator's consensus key
                    // (`serve::p2p`). What travels in the clear is said.
                    if bind_all {
                        say!(
                            "WARNING: --bind-all puts the whole client API on every interface — plain HTTP. A \
                             member's signed reads and submissions travel sealed; anonymous reads, the credential \
                             headers and the /p2p/* gossip travel in the clear, the gossip admitted only under a \
                             validator's signature. Terminate TLS in front of it if those should not be seen."
                        );
                    }
                    // An assertion about the deployment, for the per-source
                    // budgets (`serve::Config::trust_forwarded_for`).
                    let trust_forwarded_for = args.iter().any(|a| a == "--trust-forwarded-for");
                    // How coarse an IPv6 reader's budget is keyed: a /64 unless
                    // the operator coarsens it, never finer (`serve::Config::
                    // ipv6_source_prefix`).
                    let ipv6_source_prefix = match arg(args, "--ipv6-source-prefix") {
                        None => None,
                        Some(v) => {
                            let prefix: u8 = v.parse()?;
                            let range =
                                edet_node::serve::MIN_IPV6_SOURCE_PREFIX..=edet_node::serve::DEFAULT_IPV6_SOURCE_PREFIX;
                            if !range.contains(&prefix) {
                                return Err(format!(
                                    "--ipv6-source-prefix {prefix}: an IPv6 reader's budget is keyed on a prefix from \
                                     /{} to /{}; a finer one hands one host a fresh bucket per address, a coarser \
                                     one puts many customers' readers in one bucket",
                                    range.start(),
                                    range.end()
                                )
                                .into());
                            }
                            Some(prefix)
                        }
                    };
                    // How many sources' worth the /48 holding an IPv6 reader
                    // may read beside them (`serve::Config::ipv6_coarse_factor`).
                    let ipv6_coarse_factor = match arg(args, "--ipv6-coarse-factor") {
                        None => None,
                        Some(v) => {
                            let factor: u32 = v.parse()?;
                            let (min, max) =
                                (edet_node::serve::MIN_IPV6_COARSE_FACTOR, edet_node::serve::MAX_IPV6_COARSE_FACTOR);
                            match u16::try_from(factor) {
                                Ok(f) if (min..=max).contains(&f) => Some(f),
                                _ => {
                                    return Err(format!(
                                        "--ipv6-coarse-factor {factor}: the /48 holding an IPv6 reader reads from {min} \
                                         to {max} readers' worth; fewer throttles the neighbours one provider puts in \
                                         a /48 together, more hands one /48 the burst of a crowd"
                                    )
                                    .into());
                                }
                            }
                        }
                    };
                    // What one client connection may hold and for how long
                    // (`serve::ListenerLimits`): the defaults unless named.
                    let mut limits = edet_node::serve::ListenerLimits::default();
                    if let Some(v) = arg(args, "--client-max-connections") {
                        limits.max_connections =
                            v.parse().map_err(|_| format!("--client-max-connections {v}: not a number"))?;
                    }
                    if let Some(v) = arg(args, "--client-max-per-source") {
                        limits.per_source =
                            v.parse().map_err(|_| format!("--client-max-per-source {v}: not a number"))?;
                    }
                    for (flag, slot) in [
                        ("--client-header-timeout", &mut limits.header_read),
                        ("--client-request-timeout", &mut limits.request),
                        ("--client-body-timeout", &mut limits.body),
                        ("--client-idle-timeout", &mut limits.idle),
                    ] {
                        if let Some(v) = arg(args, flag) {
                            let secs: u64 = v.parse().map_err(|_| format!("{flag} {v}: not a number of seconds"))?;
                            *slot = std::time::Duration::from_secs(secs);
                        }
                    }
                    limits.validate().map_err(|e| format!("client listener: {e}"))?;
                    // How many dry runs and cold capacity pages run at once
                    // (`serve::Config::dry_run_permits`).
                    let dry_run_permits = match arg(args, "--dry-run-permits") {
                        None => None,
                        Some(v) => {
                            let n: usize = v.parse()?;
                            if n == 0 {
                                return Err("--dry-run-permits 0: at least one dry run or capacity page must be \
                                            allowed at once"
                                    .into());
                            }
                            Some(n)
                        }
                    };
                    // Harness-only, same hatch (and same warning) as
                    // `serve --allow-unsigned`; see `ClientApi`.
                    let allow_unsigned = args.iter().any(|a| a == "--allow-unsigned");
                    if allow_unsigned {
                        say!(
                            "WARNING: --allow-unsigned accepts transactions without signature verification (harness only); peers will vote every block built from them invalid"
                        );
                    }
                    Some(ClientApi {
                        port: p.parse()?,
                        allow_unsigned,
                        // A set, in any order; the node skips the entry
                        // naming its own listener (`gossip_targets`).
                        peers: arg(args, "--client-peers")
                            .unwrap_or("")
                            .split(',')
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                            .collect(),
                        cors_ports: arg(args, "--cors-port")
                            .unwrap_or("")
                            .split(',')
                            .filter_map(|s| s.parse().ok())
                            .collect(),
                        bind_all,
                        // An assertion about the deployment, not a guess: only
                        // sound when a reverse proxy OVERWRITES the header and
                        // nothing else can reach this port. Off by default,
                        // because a trusted header any client can set is a
                        // fresh rate-limit bucket per request.
                        trust_forwarded_for,
                        ipv6_source_prefix,
                        ipv6_coarse_factor,
                        limits,
                        dry_run_permits,
                    })
                }
            };

            let mut app = EdetApp::at(home_dir, client);
            // Off unless asked for; loopback alone (`engine_node::metrics_listener`).
            app.metrics = args.iter().any(|a| a == "--metrics");
            if let Some(raw) = arg(args, "--metrics-port") {
                app.metrics_port = Some(edet_node::engine_node::parse_metrics_port(raw)?);
            }
            // The first step of a coordinated upgrade: commit this height,
            // snapshot it, stop. Zero names no height (a chain starts at 1).
            if let Some(halt_at) = arg(args, "--halt-at") {
                let halt_at: u64 = halt_at.parse()?;
                if halt_at == 0 {
                    return Err("--halt-at names a committed height, and the first is 1".into());
                }
                app.halt_at = Some(halt_at);
            }
            // **How long this node may be down and still rejoin from a peer.**
            // Below `2 * snapshot_interval` the WAL could be cut inside the
            // last snapshot's own interval, leaving a hole no peer can serve,
            // so the replica floors it there whatever this says — refused here
            // instead, where the message can explain the number.
            if let Some(margin) = arg(args, "--prune-margin-blocks") {
                let margin: u64 = margin.parse()?;
                if margin < 256 {
                    return Err(format!(
                        "--prune-margin-blocks {margin} is below two snapshot intervals (256 blocks), which is the \
                         least a syncing peer can use: it needs a snapshot AND every block above it"
                    )
                    .into());
                }
                app.prune_margin_blocks = margin;
            }

            // The engine logs through `tracing`; without a subscriber
            // installed those records go nowhere, which on a validator means
            // no operational visibility at all. Installed here rather than
            // via the vendored test CLI's `logging::init` — see
            // `engine_node::write_node_home` for why that crate is gone.
            // `RUST_LOG` overrides the default when an operator needs more.
            // The same subscriber carries the watch that turns the engine's
            // safety hang into this node's halt, which no filter reaches
            // (`engine_halt`); the plain-text format is its contract.
            edet_node::engine_halt::install()?;

            let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
            rt.block_on(app.run()).map_err(|e| format!("malachite node error: {e:#}"))?;
            Ok(())
        }
    }
}

#[cfg(not(feature = "malachite"))]
pub(crate) fn malachite(_args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    say!("`malachite` needs the engine feature: cargo run -p edet-node --features malachite -- malachite ...");
    std::process::exit(2);
}
