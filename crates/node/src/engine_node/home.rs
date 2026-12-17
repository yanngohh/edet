//! A node's home directory: its layout, the protocol stamp, and the private key file.

use std::fs;
use std::path::{Path, PathBuf};

use super::genesis::{EdetGenesis, EdetPrivateKeyFile};
use super::EdetConfig;

// ---------------------------------------------------------------------------
// Config generation: an N-node loopback testnet
// ---------------------------------------------------------------------------

/// The three files that make up a node home, at the layout Malachite's own
/// CLI resolves: `<home>/config/{config.toml, genesis.json,
/// priv_validator_key.json}`.
pub(super) struct NodeHome {
    pub(super) config: PathBuf,
    pub(super) genesis: PathBuf,
    pub(super) key: PathBuf,
    /// A rotation's new key, staged before the `SetConsensusKey` that names it
    /// commits (`engine_context::KeyRing`).
    pub(super) next_key: PathBuf,
}

pub(super) fn node_home(home_dir: &Path) -> NodeHome {
    let dir = home_dir.join("config");
    NodeHome {
        config: dir.join("config.toml"),
        genesis: dir.join("genesis.json"),
        key: dir.join("priv_validator_key.json"),
        next_key: dir.join("next_validator_key.json"),
    }
}

/// Write one node home: TOML for the config, JSON for the genesis and the
/// private key.
///
/// Deliberately edet's own, rather than the vendored
/// `malachitebft_test_cli::file::{save_config, save_genesis,
/// save_priv_validator_key}`. Two reasons, and the second is the sharper one:
///
///   - the READ side never used that crate anyway (`load_config` is a
///     `toml::from_str`, `load_genesis`/`load_private_key_file` are
///     `serde_json::from_str`), so half the pair was already edet-owned and
///     this makes the formats visibly one decision instead of two;
///   - `malachitebft-test-cli` is a TEST crate, and having it in the
///     dependency graph made the desktop/mobile client unbuildable: it
///     requires `toml >= 0.8.21`, while Tauri's GTK stack pins
///     `toml_datetime = "=0.6.3"` transitively, and the two cannot be
///     satisfied together. Dropping it resolves that, and a test CLI has no
///     business in a production graph regardless.
pub(super) fn write_node_home(
    home_dir: &Path,
    config: &EdetConfig,
    genesis: &EdetGenesis,
    secret: [u8; 32],
) -> eyre::Result<()> {
    let paths = node_home(home_dir);
    if let Some(dir) = paths.config.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(&paths.config, toml::to_string_pretty(config)?)?;
    fs::write(&paths.genesis, serde_json::to_string_pretty(genesis)?)?;
    write_private_key(&paths.key, secret)?;
    write_protocol_stamp(home_dir)?;
    Ok(())
}

/// The file under a home's store naming the protocol its blocks were written
/// under (`edet_state::codec::PROTOCOL_VERSION`): one decimal number.
pub(super) fn protocol_stamp_path(home_dir: &Path) -> PathBuf {
    home_dir.join("edet-store").join("protocol")
}

/// Stamp `home_dir` with this binary's protocol. Written by every home
/// writer, by an imported snapshot, and by `upgrade`.
pub fn write_protocol_stamp(home_dir: &Path) -> eyre::Result<()> {
    let path = protocol_stamp_path(home_dir);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(&path, format!("{}\n", edet_state::codec::PROTOCOL_VERSION))?;
    Ok(())
}

/// The protocol `home_dir` is stamped with, or `None` for a home written
/// before stamps, which says nothing about its rules.
pub fn read_protocol_stamp(home_dir: &Path) -> eyre::Result<Option<u32>> {
    let path = protocol_stamp_path(home_dir);
    match fs::read_to_string(&path) {
        Ok(raw) => raw
            .trim()
            .parse::<u32>()
            .map(Some)
            .map_err(|e| eyre::eyre!("{} does not name a protocol version: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// **A binary runs only a home stamped with the protocol it speaks.** Two
/// binaries at one version hold one root for one block; at two versions they
/// hold two, and the next proposal's commitment stops the one that disagrees,
/// a fail-stop in the middle of a day with a hash for a reason. Asked at boot
/// instead, where the answer names the procedure: every validator stops at
/// one height (`--halt-at`), each home is stamped by the new binary
/// (`upgrade`), and the set starts again (`doc/runbook.md`).
///
/// A home with no stamp was written by a binary that kept no record of its
/// rules, so it is refused the same way rather than assumed: `upgrade` stamps
/// it once every validator is stopped.
pub fn check_protocol_stamp(home_dir: &Path) -> eyre::Result<()> {
    let mine = edet_state::codec::PROTOCOL_VERSION;
    let procedure = format!(
        "stop every validator at one height (`--halt-at H`), run `edet-node malachite upgrade --home {}` with this \
         binary on each, then start them again without --halt-at; see doc/runbook.md, \"Coordinated protocol \
         upgrade\"",
        home_dir.display()
    );
    match read_protocol_stamp(home_dir)? {
        Some(v) if v == mine => Ok(()),
        Some(v) => Err(eyre::eyre!(
            "this home's blocks were written under protocol {v} and this binary speaks protocol {mine}: {procedure}"
        )),
        None => Err(eyre::eyre!(
            "this home carries no protocol stamp, so the rules its blocks were written under are not on record, \
             and this binary speaks protocol {mine}: {procedure}"
        )),
    }
}

/// Write the consensus key file at 0600 — owner read/write, nobody else.
///
/// The mode is set BEFORE the bytes land, by creating the file with it, rather
/// than written-then-chmod-ed: between those two calls the key is on disk at
/// whatever the umask allowed, and "briefly world-readable" is the same
/// security property as "world-readable" against anything watching the
/// directory.
pub(super) fn write_private_key(path: &Path, secret: [u8; 32]) -> eyre::Result<()> {
    let json = serde_json::to_string_pretty(&EdetPrivateKeyFile { secret })?;
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(json.as_bytes())?;
        // An existing file keeps its old mode through `create(true)`, so say
        // it again for the overwrite case.
        fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    fs::write(path, json)?;
    Ok(())
}

/// Refuse to boot on a consensus key file any other account on the host can
/// read.
///
/// Unix only, because the mode bits are: on a platform where this cannot be
/// asked, it passes rather than pretending to have checked — and says nothing,
/// because a gate that claims to have checked what it could not is the failure
/// this whole tree is written against. Windows is not a validator platform
/// here.
pub fn refuse_permissive_key_file(path: &Path) -> eyre::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path)?.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(eyre::eyre!(
                "{} is mode {:o}: the consensus key is readable by other accounts on this host. Rotate the key \
                 (it may already have been read), then `chmod 600` the file. edet writes it 0600; something else \
                 changed it.",
                path.display(),
                mode
            ));
        }
    }
    let _ = path;
    Ok(())
}
