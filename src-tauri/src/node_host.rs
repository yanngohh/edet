//! **The node on this computer**: an `edet-node` its member runs beside the
//! desktop client, as the systemd service the runbook installs, which the
//! client watches, starts and stops.
//!
//! **The node stays its own program.** The client links none of it, runs
//! none of it and bundles no consensus: the service runs it, before the app is
//! opened and after it is closed. What the client adds is a window onto it,
//! and the two acts the service already offers, start and stop.
//!
//! **What the member names is the service**, a unit name and whether it is a
//! system service or one of this account (`HostConfig`), kept in the app's
//! configuration directory and nowhere in the WebView. Everything else is read
//! off the service's own command at every reading (`node_command`): the home,
//! the client port, the metrics port, a `--halt-at`. So every read the
//! WebView can cause is one of a closed list, about that one unit:
//!
//!   - `systemctl show` of the unit, `systemctl start` and `stop` of it;
//!   - `journalctl` of the unit, a bounded number of lines;
//!   - `status.json`, `edet-store/protocol` and `config/config.toml` under the
//!     home its command names, and no other file;
//!   - `/health` on its client port and `/metrics` on its metrics port, on
//!     127.0.0.1 alone, whatever the command binds.
//!
//! No command takes a path, a port, an argument list or a line of shell; the
//! one that takes strings (`set_up`) holds the unit name to systemd's own
//! character set and the scope to two words. Nothing here signs or submits
//! anything, and nothing here writes outside the app's own configuration.
//!
//! **Linux only.** systemd is how the runbook runs a validator, so the reads
//! and acts below exist on Linux, and every command refuses elsewhere: the
//! Settings entry and the Node section are not offered there
//! (`ui/wallet/src/lib/nodeHost.ts`). Android is not Linux here
//! (`target_os = "android"`): a phone never runs a validator.
//!
//! The parsers are platform-free and tested where they are written; the reads
//! are measured against a running node (step 5b's report).

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Where the configuration lives, under the app's configuration directory.
pub const CONFIG_FILE: &str = "node.json";

/// How many lines of the log one reading returns at the most.
pub const MAX_LOG_LINES: usize = 500;

/// How far back the halts are looked for, in lines of the log.
pub const HALT_SCAN_LINES: usize = 5_000;

/// How many halt lines one reading returns at the most, the latest.
pub const MAX_HALT_LINES: usize = 20;

/// The most bytes a page read off the node is taken to: the metrics page of a
/// validator is tens of kilobytes, a `/health` answer a few hundred bytes.
const MAX_PAGE_BYTES: u64 = 4 * 1024 * 1024;

/// The most bytes of a file under the home this module reads.
const MAX_FILE_BYTES: u64 = 256 * 1024;

/// The longest a node's halt sentence is passed on: the node's own are a few
/// hundred characters.
const MAX_REASON_CHARS: usize = 2_000;

/// Whether the service is one of the system's or one of this account's
/// (`systemctl --user`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    System,
    User,
}

impl Scope {
    /// The two words the WebView may send, and nothing else.
    pub fn parse(word: &str) -> Option<Scope> {
        match word {
            "system" => Some(Scope::System),
            "user" => Some(Scope::User),
            _ => None,
        }
    }
}

/// What the member named: the service, and whose it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostConfig {
    pub unit: String,
    pub scope: Scope,
}

/// **A systemd service unit name, and only one**: `NAME.service`, the name
/// of letters, digits and `- _ . @ : \` (systemd's own set, `\` for its
/// escapes), not starting with `-` so no unit name can read as an option, and
/// not a template (`NAME@.service`), which nothing can start.
pub fn is_unit_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".service") else { return false };
    !stem.is_empty()
        && name.len() <= 255
        && !name.starts_with('-')
        && !stem.ends_with('@')
        && stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'@' | b':' | b'\\'))
}

/// The node as its service runs it: read off the unit's command line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NodeCommand {
    /// The home (`--home`, joined with `--index` where the command has one, as
    /// the node joins them).
    pub home: String,
    pub client_port: Option<u16>,
    /// Where the metrics page is served, where the node serves one: `--metrics`
    /// or `enabled = true` in its `config.toml`, at `--metrics-port` or the
    /// port `config.toml` carries (`with_metrics_config`).
    pub metrics_port: Option<u16>,
    /// The height the command asks the node to stop at (`--halt-at`).
    pub halt_at: Option<u64>,
    /// `--metrics` on the command line, before `config.toml` is read.
    #[serde(skip)]
    metrics_flag: bool,
}

/// Why a command line is not one this screen can watch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandProblem {
    /// No `malachite` run in it: another program, or a node subcommand
    /// (`init`, `upgrade`, ...) rather than the node itself.
    NotNode,
    NoHome,
    /// A port or a height that does not parse, as the node itself would
    /// refuse it.
    BadValue,
}

impl CommandProblem {
    /// The code the WebView reads (`nodeHost.ts::REFUSALS`).
    pub fn code(self) -> &'static str {
        match self {
            CommandProblem::NotNode => "not-node",
            CommandProblem::NoHome => "no-home",
            CommandProblem::BadValue => "bad-value",
        }
    }
}

/// The first command line of a unit's `ExecStart`, as `systemctl show`
/// prints it: `{ path=P ; argv[]=A B C ; ignore_errors=no ; ... }`.
///
/// systemd prints the arguments joined by a space and unquoted, so an
/// argument that holds a space comes back as two: a home whose path holds one
/// is read wrong, and `set_up` refuses it when that path is no directory.
pub fn exec_argv(value: &str) -> Option<Vec<String>> {
    let start = value.find("argv[]=")? + "argv[]=".len();
    let rest = &value[start..];
    let end = rest.find(" ; ").unwrap_or(rest.len());
    let argv: Vec<String> = rest[..end].split_whitespace().map(String::from).collect();
    (!argv.is_empty()).then_some(argv)
}

/// **The node's run in a command line**, read as `edet-node` reads its own
/// arguments (`crates/node/src/cli/mod.rs::arg`: a flag's value is the
/// argument after it). Whatever stands before `malachite` (a path, `nice`,
/// `taskset -c ...`) is the service's business; what follows it must be the
/// run, flags only, not a subcommand.
pub fn node_command(argv: &[String]) -> Result<NodeCommand, CommandProblem> {
    let at = argv.iter().position(|a| a == "malachite").ok_or(CommandProblem::NotNode)?;
    let args = &argv[at + 1..];
    if args.first().is_some_and(|a| !a.starts_with("--")) {
        return Err(CommandProblem::NotNode);
    }
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .map(String::as_str)
    };
    let home = value("--home").ok_or(CommandProblem::NoHome)?;
    let home = match value("--index") {
        Some(index) => Path::new(home).join(index),
        None => PathBuf::from(home),
    };
    let port = |flag: &str| -> Result<Option<u16>, CommandProblem> {
        match value(flag) {
            None => Ok(None),
            Some(raw) => match raw.parse::<u16>() {
                Ok(p) if p != 0 => Ok(Some(p)),
                _ => Err(CommandProblem::BadValue),
            },
        }
    };
    let halt_at = match value("--halt-at") {
        None => None,
        Some(raw) => Some(raw.parse::<u64>().map_err(|_| CommandProblem::BadValue)?),
    };
    Ok(NodeCommand {
        home: home.to_string_lossy().into_owned(),
        client_port: port("--client-port")?,
        metrics_port: port("--metrics-port")?,
        halt_at,
        metrics_flag: args.iter().any(|a| a == "--metrics"),
    })
}

/// What a node's `config.toml` says of its metrics page: whether `[metrics]`
/// turns it on, and the port of its `listen_addr`. Read line by line: the file
/// is the node's own (`malachite init`, `testnet`), one `key = value` a line.
pub fn metrics_config(toml: &str) -> (bool, Option<u16>) {
    let mut inside = false;
    let (mut enabled, mut port) = (false, None);
    for line in toml.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line == "[metrics]";
            continue;
        }
        if !inside {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim().trim_matches('"');
        match key.trim() {
            "enabled" => enabled = value == "true",
            "listen_addr" => port = value.rsplit_once(':').and_then(|(_, p)| p.parse().ok()),
            _ => {}
        }
    }
    (enabled, port)
}

impl NodeCommand {
    /// The metrics port, once the home's `config.toml` is read: the page is
    /// served where `--metrics` or `enabled = true` asks for it, at
    /// `--metrics-port` or else the port the file carries; without either,
    /// there is none, whatever `--metrics-port` says (the node refuses that
    /// start anyway).
    pub fn with_metrics_config(mut self, config: Option<&str>) -> Self {
        let (enabled, port) = config.map(metrics_config).unwrap_or((false, None));
        self.metrics_port = if self.metrics_flag || enabled { self.metrics_port.or(port) } else { None };
        self
    }
}

/// `systemctl show` output: one `KEY=VALUE` a line.
pub fn properties(text: &str) -> BTreeMap<&str, &str> {
    text.lines().filter_map(|l| l.split_once('=')).collect()
}

/// The service as systemd reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UnitState {
    /// `LoadState`: `loaded`, or `not-found` for a unit systemd does not know.
    pub load: String,
    /// `ActiveState`: `active`, `activating`, `deactivating`, `inactive`,
    /// `failed`, ...
    pub active: String,
    /// `SubState`: `running`, `auto-restart`, `dead`, `failed`, ...
    pub sub: String,
    pub main_pid: u32,
    /// When its main process last started and last ended, unix seconds.
    pub started_secs: Option<u64>,
    pub exited_secs: Option<u64>,
    /// How its main process last ended: `exited` (with `exit_status` its exit
    /// status), `killed` or `dumped` (with `exit_status` the signal), or `""`
    /// where systemd keeps no record: it has not run since systemd started, or
    /// systemd unloaded the unit once it was inactive (a unit nothing wants,
    /// such as one not enabled, is unloaded, and its last run with it).
    pub exit_code: String,
    pub exit_status: i32,
    /// `Result`: `success`, `exit-code`, `signal`, `start-limit-hit`, ...
    pub result: String,
}

/// The properties `systemctl show` is asked for.
pub const SHOW_PROPERTIES: &str = "LoadState,ActiveState,SubState,MainPID,ExecMainStartTimestamp,\
                                   ExecMainExitTimestamp,ExecMainCode,ExecMainStatus,Result,ExecStart";

/// `@SECONDS`, as `--timestamp=unix` prints a time; empty where there is none.
fn unix_time(value: &str) -> Option<u64> {
    value.strip_prefix('@')?.parse().ok()
}

pub fn unit_state(props: &BTreeMap<&str, &str>) -> UnitState {
    let text = |k: &str| props.get(k).copied().unwrap_or_default().to_string();
    // `si_code` of the main process's end (`CLD_EXITED` and the two signals).
    let exit_code = match props.get("ExecMainCode").copied() {
        Some("1") => "exited",
        Some("2") => "killed",
        Some("3") => "dumped",
        _ => "",
    };
    UnitState {
        load: text("LoadState"),
        active: text("ActiveState"),
        sub: text("SubState"),
        main_pid: props.get("MainPID").and_then(|v| v.parse().ok()).unwrap_or(0),
        started_secs: props.get("ExecMainStartTimestamp").and_then(|v| unix_time(v)),
        exited_secs: props.get("ExecMainExitTimestamp").and_then(|v| unix_time(v)),
        exit_code: exit_code.to_string(),
        exit_status: props.get("ExecMainStatus").and_then(|v| v.parse().ok()).unwrap_or(0),
        result: text("Result"),
    }
}

/// What the node's `/health` answered: `ok` (200), or a halt (503) with the
/// height it stopped at and its own two sentences (`serve::http::halt_guard`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Health {
    pub status: u16,
    pub halted_at_height: Option<u64>,
    pub error: Option<String>,
    pub reason: Option<String>,
}

pub fn health(status: u16, body: &[u8]) -> Health {
    let json: Option<serde_json::Value> = (status != 200).then(|| serde_json::from_slice(body).ok()).flatten();
    let words = |k: &str| {
        json.as_ref()
            .and_then(|j| j.get(k))
            .and_then(|v| v.as_str())
            .map(|s| s.chars().take(MAX_REASON_CHARS).collect::<String>())
    };
    Health {
        status,
        halted_at_height: json.as_ref().and_then(|j| j.get("halted_at_height")).and_then(|v| v.as_u64()),
        error: words("error"),
        reason: words("reason"),
    }
}

/// The figures the Node screen reads off the metrics page, each absent where
/// the page does not carry it.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Metrics {
    pub height: Option<u64>,
    pub tip_age_secs: Option<u64>,
    pub halted: Option<bool>,
    pub peers: Option<u64>,
    pub round: Option<i64>,
    pub resident_bytes: Option<u64>,
}

/// **The page's lines this screen reads**: `NAME{LABELS} VALUE`, the first of
/// each name (one moniker a node).
pub fn metrics(page: &str) -> Metrics {
    let mut m = Metrics::default();
    for line in page.lines() {
        if line.starts_with('#') {
            continue;
        }
        let (name, rest) = match line.find('{') {
            Some(brace) => match line.rfind('}') {
                Some(close) if close > brace => (&line[..brace], &line[close + 1..]),
                _ => continue,
            },
            None => match line.split_once(' ') {
                Some((name, rest)) => (name, rest),
                None => continue,
            },
        };
        let Some(value) = rest.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()) else { continue };
        if !value.is_finite() {
            continue;
        }
        let whole = || (value >= 0.0).then_some(value as u64);
        match name.trim() {
            "edet_ledger_height" if m.height.is_none() => m.height = whole(),
            "edet_ledger_tip_age_seconds" if m.tip_age_secs.is_none() => m.tip_age_secs = whole(),
            "edet_ledger_halted" if m.halted.is_none() => m.halted = Some(value != 0.0),
            "malachitebft_core_consensus_connected_peers" if m.peers.is_none() => m.peers = whole(),
            "malachitebft_core_consensus_round" if m.round.is_none() => m.round = Some(value as i64),
            "edet_process_resident_bytes" if m.resident_bytes.is_none() => m.resident_bytes = whole(),
            _ => {}
        }
    }
    m
}

/// An HTTP/1 answer: its status and its body (the node answers an HTTP/1.0
/// request with the body up to the close).
pub fn http_answer(raw: &[u8]) -> Option<(u16, &[u8])> {
    let head_end = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..head_end]).ok()?;
    let status = head.lines().next()?.split_whitespace().nth(1)?.parse().ok()?;
    Some((status, &raw[head_end + 4..]))
}

/// `status.json`: the node's last committed height, the chain it is of, and
/// when the node wrote it, by this computer's clock.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StatusFile {
    pub height: u64,
    pub modified_secs: u64,
    pub chain_id: Option<String>,
}

pub fn status_file(text: &str, modified_secs: u64) -> Option<StatusFile> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    Some(StatusFile {
        height: v.get("height")?.as_u64()?,
        modified_secs,
        chain_id: v.get("chain_id").and_then(|c| c.as_str()).map(String::from),
    })
}

/// The lines of a log that name a halt: the node's `HALT:` lines, a
/// panic's, and the error the process exits with (`Error: ...`, as `main`
/// returns it, a refusal at start among them), the latest `MAX_HALT_LINES`.
/// Not `HALT-AT:`: a stop at the height the command asked for is no failure,
/// and the screen says it where it stands, beside the upgrade.
pub fn halt_lines(lines: &[String]) -> Vec<String> {
    let hits: Vec<&String> = lines
        .iter()
        .filter(|l| l.contains("HALT:") || l.contains("panicked at") || l.contains("]: Error: "))
        .collect();
    hits[hits.len().saturating_sub(MAX_HALT_LINES)..]
        .iter()
        .map(|l| l.to_string())
        .collect()
}

/// One reading of the node, everything this screen knows at once.
#[derive(Clone, Debug, Serialize)]
pub struct Reading {
    /// This computer's clock when the reading was taken, unix seconds: the
    /// clock `status.json`'s time and the unit's are on.
    pub now_secs: u64,
    pub unit: Option<UnitState>,
    /// What `systemctl` said when it gave no answer.
    pub unit_error: Option<String>,
    pub command: Option<NodeCommand>,
    /// Why the unit's command is not one this screen can read
    /// (`CommandProblem::code`).
    pub command_problem: Option<&'static str>,
    /// `None`: nothing answered on the client port.
    pub health: Option<Health>,
    /// `None`: no metrics port, or nothing answered on it.
    pub metrics: Option<Metrics>,
    /// `None`: no `status.json` this account can read yet.
    pub status: Option<StatusFile>,
    /// The protocol the home is written for (`edet-store/protocol`).
    pub protocol: Option<u32>,
}

/// A log's lines, and what `journalctl` said on its error stream, if anything
/// (an account that may not read the system journal is told so there).
#[derive(Clone, Debug, Default, Serialize)]
pub struct LogLines {
    pub lines: Vec<String>,
    pub note: Option<String>,
}

/// What `set_up` found: the unit, and the command read off it.
#[derive(Clone, Debug, Serialize)]
pub struct Setup {
    pub unit: String,
    pub scope: Scope,
    pub command: NodeCommand,
}

#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(target_os = "linux")]
mod linux {
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, SocketAddr, TcpStream};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output, Stdio};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use tauri::{AppHandle, Manager};

    use super::*;

    /// How long `systemctl show` and `journalctl` may take.
    const READ_TIMEOUT: Duration = Duration::from_secs(5);
    /// How long a start or a stop may wait: a system service asks the
    /// administrator's password through the desktop's polkit agent first.
    const ACT_TIMEOUT: Duration = Duration::from_secs(120);
    /// How long a connection to the node's loopback ports may take, and a
    /// read on it.
    const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
    const HTTP_TIMEOUT: Duration = Duration::from_secs(3);

    fn now_secs() -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
    }

    fn config_path(app: &AppHandle) -> Result<PathBuf, String> {
        app.path()
            .app_config_dir()
            .map(|d| d.join(CONFIG_FILE))
            .map_err(|e| e.to_string())
    }

    /// The service the member named, if any. A file that does not hold a
    /// unit name is read as none.
    pub fn load(app: &AppHandle) -> Option<HostConfig> {
        let raw = std::fs::read_to_string(config_path(app).ok()?).ok()?;
        let config: HostConfig = serde_json::from_str(&raw).ok()?;
        is_unit_name(&config.unit).then_some(config)
    }

    fn save(app: &AppHandle, config: &HostConfig) -> Result<(), String> {
        let path = config_path(app)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("json.tmp");
        let json = serde_json::to_vec_pretty(config).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }

    /// Forget the service. The node and its service are not touched.
    pub fn forget(app: &AppHandle) -> Result<(), String> {
        match std::fs::remove_file(config_path(app)?) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Run a program with no shell and no input, its output bounded, and kill
    /// it past `timeout`.
    fn run(mut command: Command, timeout: Duration) -> Result<Output, String> {
        command
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|e| e.to_string())?;
        let drain = |pipe: Option<Box<dyn Read + Send>>| {
            std::thread::spawn(move || {
                let mut out = Vec::new();
                if let Some(pipe) = pipe {
                    let _ = pipe.take(MAX_PAGE_BYTES).read_to_end(&mut out);
                }
                out
            })
        };
        let stdout = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
        let stderr = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
        let deadline = Instant::now() + timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("no answer within {} s", timeout.as_secs()));
                }
                Err(e) => return Err(e.to_string()),
            }
        };
        Ok(Output { status, stdout: stdout.join().unwrap_or_default(), stderr: stderr.join().unwrap_or_default() })
    }

    fn systemctl(config: &HostConfig) -> Command {
        let mut command = Command::new("systemctl");
        if config.scope == Scope::User {
            command.arg("--user");
        }
        command
    }

    /// What systemd says of the unit, or its own words when it says nothing.
    fn show(config: &HostConfig) -> Result<String, String> {
        let mut command = systemctl(config);
        command.args(["show", "--timestamp=unix", "-p", SHOW_PROPERTIES, "--", &config.unit]);
        let out = run(command, READ_TIMEOUT)?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// A file under the home, bounded; `None` where this account cannot read it.
    fn home_file(home: &Path, relative: &str) -> Option<(String, u64)> {
        let path = home.join(relative);
        let meta = std::fs::metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
            return None;
        }
        let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
        Some((std::fs::read_to_string(&path).ok()?, modified))
    }

    /// `GET path` on 127.0.0.1:port, HTTP/1.0, bounded in time and size.
    fn loopback_get(port: u16, path: &str) -> Option<(u16, Vec<u8>)> {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).ok()?;
        stream.set_read_timeout(Some(HTTP_TIMEOUT)).ok()?;
        stream.set_write_timeout(Some(HTTP_TIMEOUT)).ok()?;
        stream
            .write_all(format!("GET {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").as_bytes())
            .ok()?;
        let mut raw = Vec::new();
        stream.take(MAX_PAGE_BYTES).read_to_end(&mut raw).ok()?;
        let (status, body) = http_answer(&raw)?;
        Some((status, body.to_vec()))
    }

    /// The command the unit runs, with the home's `config.toml` read for the
    /// metrics page.
    fn command_of(props: &BTreeMap<&str, &str>) -> Result<NodeCommand, CommandProblem> {
        let argv = props
            .get("ExecStart")
            .and_then(|v| exec_argv(v))
            .ok_or(CommandProblem::NotNode)?;
        let command = node_command(&argv)?;
        let config = home_file(Path::new(&command.home), "config/config.toml").map(|(text, _)| text);
        Ok(command.with_metrics_config(config.as_deref()))
    }

    /// **Name the service to watch**: refused, with a code the WebView words
    /// (`code: detail`), unless systemd knows the unit and its command runs a
    /// node whose home is a directory here and that serves a client port.
    pub fn set_up(app: &AppHandle, unit: String, scope: String) -> Result<Setup, String> {
        if !is_unit_name(&unit) {
            return Err("unit-name: not a service unit name".into());
        }
        let scope = Scope::parse(&scope).ok_or("scope: neither system nor user")?;
        let config = HostConfig { unit, scope };
        let shown = show(&config).map_err(|e| format!("systemctl: {e}"))?;
        let props = properties(&shown);
        if props.get("LoadState").copied() != Some("loaded") {
            return Err(format!("not-found: {}", props.get("LoadState").copied().unwrap_or_default()));
        }
        let command = command_of(&props).map_err(|p| format!("{}: {}", p.code(), config.unit))?;
        if command.client_port.is_none() {
            return Err("no-client-port: the command names no --client-port".into());
        }
        if !Path::new(&command.home).is_dir() {
            return Err(format!("home: {}", command.home));
        }
        save(app, &config)?;
        Ok(Setup { unit: config.unit, scope: config.scope, command })
    }

    /// **One reading of the node**: systemd's word on the unit, then what the
    /// node itself says on its loopback ports and in its home.
    pub fn read(config: &HostConfig) -> Reading {
        let mut reading = Reading {
            now_secs: now_secs(),
            unit: None,
            unit_error: None,
            command: None,
            command_problem: None,
            health: None,
            metrics: None,
            status: None,
            protocol: None,
        };
        let shown = match show(config) {
            Ok(shown) => shown,
            Err(e) => {
                reading.unit_error = Some(e);
                return reading;
            }
        };
        let props = properties(&shown);
        reading.unit = Some(unit_state(&props));
        let command = match command_of(&props) {
            Ok(command) => command,
            Err(problem) => {
                reading.command_problem = Some(problem.code());
                return reading;
            }
        };
        let home = PathBuf::from(&command.home);
        reading.health = command
            .client_port
            .and_then(|port| loopback_get(port, "/health"))
            .map(|(status, body)| health(status, &body));
        reading.metrics = command
            .metrics_port
            .and_then(|port| loopback_get(port, "/metrics"))
            .filter(|(status, _)| *status == 200)
            .map(|(_, body)| metrics(&String::from_utf8_lossy(&body)));
        reading.status = home_file(&home, "status.json").and_then(|(text, modified)| status_file(&text, modified));
        reading.protocol = home_file(&home, "edet-store/protocol").and_then(|(text, _)| text.trim().parse().ok());
        // Read once the files are: a commit between the two would date the
        // file after the reading.
        reading.now_secs = now_secs().max(reading.status.as_ref().map_or(0, |s| s.modified_secs));
        reading.command = Some(command);
        reading
    }

    /// The last `lines` lines of the unit's log, `MAX_LOG_LINES` at the most.
    pub fn log(config: &HostConfig, lines: usize) -> Result<LogLines, String> {
        let mut command = Command::new("journalctl");
        if config.scope == Scope::User {
            command.arg("--user");
        }
        let count = lines.clamp(1, HALT_SCAN_LINES).to_string();
        command.args(["-u", &config.unit, "-n", &count, "--no-pager", "-o", "short-iso"]);
        let out = run(command, READ_TIMEOUT)?;
        let note = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !out.status.success() {
            return Err(if note.is_empty() { format!("journalctl ended with {}", out.status) } else { note });
        }
        Ok(LogLines {
            lines: String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect(),
            note: (!note.is_empty()).then_some(note),
        })
    }

    /// The halt lines among the last `HALT_SCAN_LINES` of the unit's log.
    pub fn halts(config: &HostConfig) -> Result<LogLines, String> {
        let all = log(config, HALT_SCAN_LINES)?;
        Ok(LogLines { lines: halt_lines(&all.lines), note: all.note })
    }

    /// Which of the two acts.
    #[derive(Clone, Copy)]
    pub enum Act {
        Start,
        Stop,
    }

    /// **Start or stop the service**, as `systemctl` would from a shell: a
    /// system service asks the administrator's password through the desktop's
    /// polkit agent, and a refusal comes back in systemd's words. It waits for
    /// the job, not for the node: a start returns once the process runs (the
    /// readings show it open), a stop once it has ended. Waiting is what brings
    /// a refused job's words back: `--no-block` answers success for a start
    /// systemd then refuses (a unit past `StartLimitBurst`, measured).
    pub fn act(config: &HostConfig, act: Act) -> Result<(), String> {
        let mut command = systemctl(config);
        let verb = match act {
            Act::Start => "start",
            Act::Stop => "stop",
        };
        command.args([verb, "--", &config.unit]);
        let out = run(command, ACT_TIMEOUT)?;
        if out.status.success() {
            Ok(())
        } else {
            let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(if said.is_empty() { format!("systemctl {verb} ended with {}", out.status) } else { said })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(line: &str) -> Vec<String> {
        line.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn a_unit_name_is_a_service_name_and_nothing_else() {
        for good in ["edet-node.service", "edet@0.service", "edet_node.v2.service", "a\\x2db.service"] {
            assert!(is_unit_name(good), "{good}");
        }
        for bad in [
            "",
            "edet-node",
            ".service",
            "-H.service",
            "--user.service",
            "edet@.service",
            "edet node.service",
            "edet;rm.service",
            "edet/../x.service",
            "edet$(x).service",
            "edet-node.socket",
            "edet-node.service\n",
            &format!("{}.service", "a".repeat(250)),
        ] {
            assert!(!is_unit_name(bad), "{bad:?} must be refused");
        }
    }

    #[test]
    fn a_scope_is_one_of_two_words() {
        assert_eq!(Scope::parse("system"), Some(Scope::System));
        assert_eq!(Scope::parse("user"), Some(Scope::User));
        for bad in ["", "System", "--user", "root", "user "] {
            assert_eq!(Scope::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_command_is_read_off_systemds_exec_start() {
        let shown = "{ path=/opt/edet/edet-node ; argv[]=/opt/edet/edet-node malachite --home /var/lib/edet \
                     --client-port 7001 --metrics --halt-at 900 ; ignore_errors=no ; start_time=[n/a] ; \
                     stop_time=[n/a] ; pid=0 ; code=(null) ; status=0/0 }";
        let argv = exec_argv(shown).expect("argv");
        assert_eq!(argv[0], "/opt/edet/edet-node");
        assert_eq!(argv.last().map(String::as_str), Some("900"));
        let command = node_command(&argv).expect("a node").with_metrics_config(None);
        assert_eq!(command.home, "/var/lib/edet");
        assert_eq!(command.client_port, Some(7001));
        assert_eq!(command.halt_at, Some(900));
        // `--metrics` with no port and no config.toml: no port to read.
        assert_eq!(command.metrics_port, None);
        assert_eq!(exec_argv("{ path=/x ; ignore_errors=no }"), None);
        assert_eq!(exec_argv(""), None);
    }

    #[test]
    fn the_home_joins_the_index_as_the_node_does() {
        let command =
            node_command(&argv("taskset -c 0-15 /b/edet-node malachite --home /h --index 2 --client-port 35110"))
                .expect("a node");
        assert_eq!(Path::new(&command.home), Path::new("/h").join("2"));
        assert_eq!(command.client_port, Some(35110));
        assert_eq!(command.halt_at, None);
    }

    #[test]
    fn only_the_nodes_own_run_is_watched() {
        assert_eq!(node_command(&argv("/usr/bin/sleep 100")), Err(CommandProblem::NotNode));
        assert_eq!(node_command(&argv("edet-node malachite upgrade --home /h")), Err(CommandProblem::NotNode));
        assert_eq!(node_command(&argv("edet-node malachite --client-port 7001")), Err(CommandProblem::NoHome));
        assert_eq!(
            node_command(&argv("edet-node malachite --home /h --client-port 70000")),
            Err(CommandProblem::BadValue)
        );
        assert_eq!(node_command(&argv("edet-node malachite --home /h --client-port 0")), Err(CommandProblem::BadValue));
        assert_eq!(node_command(&argv("edet-node malachite --home /h --halt-at soon")), Err(CommandProblem::BadValue));
        // No client port is a command this module reads; `set_up` refuses it.
        assert_eq!(
            node_command(&argv("edet-node malachite --home /h"))
                .expect("a node")
                .client_port,
            None
        );
    }

    #[test]
    fn the_metrics_port_follows_the_flag_and_config_toml() {
        let toml = "moniker = \"edet-0\"\n[consensus.p2p]\nlisten_addr = \"/ip4/127.0.0.1/tcp/35100\"\n\
                    [metrics]\nenabled = false\nlisten_addr = \"127.0.0.1:35200\"\n[runtime]\nflavor = \"x\"\n";
        assert_eq!(metrics_config(toml), (false, Some(35200)));
        let read = |line: &str, config: Option<&str>| {
            node_command(&argv(line))
                .expect("a node")
                .with_metrics_config(config)
                .metrics_port
        };
        // The flag turns the page on at the file's port.
        assert_eq!(read("n malachite --home /h --metrics", Some(toml)), Some(35200));
        // ...or at its own.
        assert_eq!(read("n malachite --home /h --metrics --metrics-port 35300", Some(toml)), Some(35300));
        // Neither the flag nor `enabled`: no page.
        assert_eq!(read("n malachite --home /h", Some(toml)), None);
        // `enabled = true` serves it without the flag.
        let on = toml.replace("enabled = false\nlisten", "enabled = true\nlisten");
        assert_eq!(metrics_config(&on), (true, Some(35200)));
        assert_eq!(read("n malachite --home /h", Some(&on)), Some(35200));
    }

    #[test]
    fn systemds_word_on_the_unit_is_read() {
        let shown = "LoadState=loaded\nActiveState=inactive\nSubState=dead\nMainPID=0\n\
                     ExecMainStartTimestamp=@1797672868\nExecMainExitTimestamp=@1797672900\nExecMainCode=2\n\
                     ExecMainStatus=15\nResult=success\nExecStart={ path=/x ; argv[]=/x ; ignore_errors=no }\n";
        let unit = unit_state(&properties(shown));
        assert_eq!(unit.load, "loaded");
        assert_eq!(unit.active, "inactive");
        assert_eq!(unit.started_secs, Some(1_797_672_868));
        assert_eq!(unit.exited_secs, Some(1_797_672_900));
        assert_eq!(unit.exit_code, "killed");
        assert_eq!(unit.exit_status, 15);
        let never = unit_state(&properties("LoadState=not-found\nExecMainStartTimestamp=\nExecMainCode=0\n"));
        assert_eq!(never.load, "not-found");
        assert_eq!(never.started_secs, None);
        assert_eq!(never.exit_code, "");
    }

    #[test]
    fn a_halt_is_read_off_the_health_answer() {
        let ok = health(200, b"ok");
        assert_eq!((ok.status, ok.halted_at_height, ok.error.as_deref()), (200, None, None));
        let body = br#"{"error":"this node stopped: its store refused a block it had applied","halted_at_height":41,"reason":"the block log could not be written"}"#;
        let halted = health(503, body);
        assert_eq!(halted.halted_at_height, Some(41));
        assert_eq!(halted.error.as_deref(), Some("this node stopped: its store refused a block it had applied"));
        assert_eq!(halted.reason.as_deref(), Some("the block log could not be written"));
        // A 503 with a body that is not the node's: a halt with no words.
        let bare = health(503, b"<html>");
        assert_eq!((bare.halted_at_height, bare.reason), (None, None));
    }

    #[test]
    fn the_metrics_page_gives_the_screens_figures() {
        let page = "# HELP edet_ledger_height the height\n# TYPE edet_ledger_height gauge\n\
                    edet_ledger_height{moniker=\"edet-0\"} 8\n\
                    edet_ledger_tip_age_seconds{moniker=\"edet-0\"} 1\n\
                    edet_ledger_halted{moniker=\"edet-0\"} 0\n\
                    edet_process_resident_bytes{moniker=\"edet-0\"} 27897856\n\
                    malachitebft_core_consensus_connected_peers{moniker=\"a moniker\"} 3\n\
                    malachitebft_core_consensus_height{moniker=\"edet-0\"} 9\n\
                    malachitebft_core_consensus_round{moniker=\"edet-0\"} 2\n\
                    # EOF\n";
        let m = metrics(page);
        assert_eq!(m.height, Some(8));
        assert_eq!(m.tip_age_secs, Some(1));
        assert_eq!(m.halted, Some(false));
        assert_eq!(m.resident_bytes, Some(27_897_856));
        assert_eq!(m.peers, Some(3), "a label value holding a space");
        assert_eq!(m.round, Some(2));
        assert_eq!(metrics("edet_ledger_halted 1\n").halted, Some(true));
        assert_eq!(metrics("garbage\n{}\n"), Metrics::default());
    }

    #[test]
    fn an_http_answer_is_split_into_status_and_body() {
        let raw = b"HTTP/1.1 503 Service Unavailable\r\ncontent-type: application/json\r\n\r\n{\"a\":1}";
        assert_eq!(http_answer(raw), Some((503, &b"{\"a\":1}"[..])));
        assert_eq!(http_answer(b"HTTP/1.1 200 OK\r\n\r\nok"), Some((200, &b"ok"[..])));
        assert_eq!(http_answer(b"HTTP/1.1 200 OK\r\n"), None, "no end of the head");
        assert_eq!(http_answer(b"garbage\r\n\r\n"), None);
    }

    #[test]
    fn the_status_file_carries_height_and_chain() {
        let s = status_file("{\"height\": 12, \"state_hash\": \"ab\", \"chain_id\": \"edet-dev\"}", 100).expect("read");
        assert_eq!(s, StatusFile { height: 12, modified_secs: 100, chain_id: Some("edet-dev".into()) });
        // A file an older build wrote: no chain, still a height.
        assert_eq!(
            status_file("{\"height\": 3, \"state_hash\": \"ab\"}", 5)
                .expect("read")
                .chain_id,
            None
        );
        assert_eq!(status_file("{\"height\": -1}", 5), None);
        assert_eq!(status_file("not json", 5), None);
    }

    #[test]
    fn the_halt_lines_are_the_latest_that_name_one() {
        let mut lines: Vec<String> = (0..30).map(|i| format!("line {i}")).collect();
        lines.push("x HALT: the block certified at height 5 does not commit here".into());
        lines.push("x thread 'a' panicked at src/x.rs:1".into());
        lines.push("x HALT-AT: committed height 9 as asked".into());
        lines.push("x Halted is not a halt line".into());
        lines.push("x edet-node[7]: ERROR Error publishing message: NoPeersSubscribedToTopic".into());
        lines.push("x edet-node[7]: Error: \"malachite node error: this home is at height 80\"".into());
        let halts = halt_lines(&lines);
        assert_eq!(halts.len(), 3, "{halts:?}");
        assert!(halts[1].contains("panicked at"));
        assert!(halts[2].contains("]: Error: "));
        let many: Vec<String> = (0..50).map(|i| format!("HALT: {i}")).collect();
        let kept = halt_lines(&many);
        assert_eq!(kept.len(), MAX_HALT_LINES);
        assert_eq!(kept.last().map(String::as_str), Some("HALT: 49"));
    }
}
