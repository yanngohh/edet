//! The binary's subcommands: the helpers they share live here, and each command lives in
//! the file named for its subject.

use edet_state::State;

mod dev;
mod genesis;
mod malachite;

pub(crate) use dev::{demo, dev_phrases};
pub(crate) use genesis::genesis_cmd;
pub(crate) use malachite::malachite;

fn key(n: u8) -> [u8; 32] {
    [n; 32]
}

fn genesis() -> Result<State, Box<dyn std::error::Error>> {
    let mut st = State::default();
    for i in 0..5u8 {
        st.add_seed_member(vec![key(i + 1)], 25_000.0)?;
    }
    Ok(st)
}

/// Decode exactly 32 bytes of hex into an Ed25519 public key, rejecting
/// anything that is not valid hex, not 32 bytes, or not a point Ed25519
/// actually accepts (`VerifyingKey::from_bytes` rejects a torsion/garbage
/// encoding the same way signature verification later would) — a bad key
/// pasted into a genesis file must fail HERE, not at first boot.
#[cfg(feature = "malachite")]
fn parse_pubkey_hex(s: &str) -> Result<[u8; 32], String> {
    if s.len() != 64 {
        return Err(format!("expected a 64-character hex-encoded 32-byte public key, got {} characters", s.len()));
    }
    let mut out = [0u8; 32];
    for (i, chunk) in out.iter_mut().enumerate() {
        let byte_str = &s[i * 2..i * 2 + 2];
        *chunk = u8::from_str_radix(byte_str, 16).map_err(|_| format!("{s} is not valid hex"))?;
    }
    ed25519_dalek::VerifyingKey::from_bytes(&out).map_err(|e| format!("{s} is not a valid Ed25519 public key: {e}"))?;
    Ok(out)
}

#[cfg_attr(not(feature = "malachite"), allow(dead_code))]
fn arg<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}
