//! The edet state machine: objects, transitions, and invariants.
//!
//! Engine-agnostic by design: `apply(state, tx, signers, time)` is a pure
//! transition function over owned state — no I/O, no clock, no network. A
//! consensus driver (or a test) owns ordering and signature verification.

pub mod apply;
pub mod attest;
pub mod bond;
pub mod codec;
pub mod corridor;
pub mod errors;
pub mod invariants;
pub mod journal;
mod loss;
pub mod params;
pub mod possession;
pub mod root;
mod sale;
pub mod seed;
pub mod shape;
pub mod shared;
pub mod state;
pub mod tx;
pub mod types;

pub use apply::{apply, apply_with_cache, authorises, retired_key_signs_as_buyer};
pub use errors::{Error, Res};
pub use sale::count;
pub use sale::{in_kind_part, pays_down, repays};
pub use state::State;
pub use tx::Tx;
