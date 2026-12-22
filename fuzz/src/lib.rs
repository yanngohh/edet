//! **Coverage-guided fuzz targets for what a hostile party's bytes reach**: the
//! block, transaction, state and engine decoders, the corridor, sealed-envelope,
//! viewer-credential and pass parsers, and the transition function under the audit,
//! driven by derived `Arbitrary` shapes and by the deterministic adversarial
//! generator.
//!
//! One `pub fn <target>(data: &[u8])` for each, which panics only on a violated
//! property. `fuzz_targets/<target>.rs` is the thin file cargo-fuzz links
//! libFuzzer into; `tests/corpus.rs` runs the same bodies over the committed
//! inputs on a stable compiler, so `just ci` holds what the fuzz found without
//! a fuzzer. `seeds/<target>/` holds real encodings to start from and
//! `regressions/<target>/` the minimized inputs that once crashed one.
//!
//! The crate is its own workspace (see `Cargo.toml`): nothing in the tree's
//! build links it.

pub mod engine;
pub mod parsers;
pub mod scene;
pub mod seeds;
pub mod sequence;
pub mod structured;
pub mod wire;

pub use engine::engine_codec;
pub use parsers::{corridor, pass_bytes, sealed_open, viewer_credential};
pub use sequence::apply_sequence;
pub use structured::apply_structured;
pub use wire::{block_decode, state_decode, tx_json};

/// A target's body: the input, and a panic on a violated property.
pub type Body = fn(&[u8]);

/// Every target by name, in the order the gates run them: the body each fuzz
/// binary calls.
pub const TARGETS: &[(&str, Body)] = &[
    ("block_decode", block_decode),
    ("tx_json", tx_json),
    ("state_decode", state_decode),
    ("engine_codec", engine_codec),
    ("apply_sequence", apply_sequence),
    ("apply_structured", apply_structured),
    ("corridor", corridor),
    ("sealed_open", sealed_open),
    ("viewer_credential", viewer_credential),
    ("pass_bytes", pass_bytes),
];

/// **What the fuzz found and the tree has not fixed**, by the target it was
/// found by: the body that asks the property of everything, which the
/// reproducers under `findings/<target>/` fail. They are kept apart from
/// `regressions/`, which the gate holds green; `tests/corpus.rs` names each
/// with the one line that says what it is, and says so when one stops failing.
pub const FINDINGS: &[(&str, Body)] = &[];
