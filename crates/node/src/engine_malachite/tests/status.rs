//! Tests of the status file a node writes after each commit.

use crate::engine_malachite::status::write_status;

/// **The file names the chain its height is of**, beside the height and the
/// state hash, and replaces itself whole.
///
/// The desktop client's Node screen compares this height with the heights
/// the wallet reads for the network it signs for, and only where the two
/// chains are one: a height of another chain is no measure of how far this
/// node is behind. A file without the id leaves that screen comparing
/// nothing, and a file the next write appends to is no JSON at all.
///
/// Mutation that bites: skip `chain_id` when `EngineStatus` is written; the
/// assertion on it fails.
#[test]
fn the_status_file_names_the_chain_its_height_is_of() {
    let dir = std::env::temp_dir().join(format!("edet-status-file-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let path = dir.join("status.json");

    write_status(&path, 7, [0xab; 32], "edet-dev");
    let first: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("written")).expect("json");
    assert_eq!(first["height"], 7);
    assert_eq!(first["state_hash"], "ab".repeat(32));
    assert_eq!(first["chain_id"], "edet-dev");

    write_status(&path, 8, [0xcd; 32], "edet-dev");
    let second: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("written")).expect("json");
    assert_eq!(second["height"], 8, "the next commit replaces the file");
    assert!(!dir.join("status.json.tmp").exists(), "the temporary file is renamed over it");

    std::fs::remove_dir_all(&dir).ok();
}
