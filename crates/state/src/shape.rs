//! **The state's earlier shapes, and the way from each to this build's.**
//!
//! A change to the hashed state's shape (a type in it, the root's leaf
//! encoding) is crossed at a coordinated halt by `upgrade`, which reads the
//! halted home's snapshot with the TYPES of the shape that wrote it and
//! converts it here, a shape at a time, into the shape this build reads; the
//! chain keeps its id, its salt and its history. Nothing but types is kept of
//! a retired shape: the snapshot is a state, not a chain of blocks, so no old
//! rule has to run to read it, and the blocks above the halt are this build's.
//!
//! **A retired shape is frozen as its build wrote it**, each in a module of
//! its own (`s16`, `s17`, `s20`): a copy of every type the next shape changed,
//! and of every type that holds one up to `State`, the rest the next shape's
//! own. Its descriptor, traced off the real build of that stamp, is pinned
//! beside the crate (`shapes/16.json`, `shapes/17.json`, `shapes/20.json`),
//! and `tests/shape.rs` holds the
//! frozen types to it, so a frozen module reads every byte its build wrote
//! and reads it the same way; the current shape's descriptor is pinned there
//! too (`just shape-pin`), so a change of shape that nobody froze and
//! converted fails before it reaches a home.
//!
//! A change of shape ships, together: the shape before it frozen here, with
//! its converter (`into_next`, an exhaustive move of every field), the
//! module's descriptor pinned off the build that wrote it, the stamp in
//! [`RETIRED`], and `STATE_SHAPE_STAMP` raised to the new protocol.

use crate::codec::{self, CodecError, STATE_SHAPE_STAMP};
use crate::State;

pub mod s16;
pub mod s17;
pub mod s20;

/// **The retired shapes this build converts**, oldest first, each named by
/// the first protocol stamp that wrote it; each holds every stamp from it to
/// the next. A home of a shape older than the first is re-founded: a new
/// genesis, as before any converter existed.
pub const RETIRED: &[u32] = &[16, 17, 20];

/// **The shape a home stamped `protocol` holds**: this build's for every stamp
/// at or past `STATE_SHAPE_STAMP` (a later stamp's home is read as this
/// build's shape, which is what the runbook's way back from an upgrade that
/// kept the shape relies on), a retired shape's for the stamps it covers,
/// and `None` below the oldest this build converts.
pub fn shape_of(protocol: u32) -> Option<u32> {
    if protocol >= STATE_SHAPE_STAMP {
        return Some(STATE_SHAPE_STAMP);
    }
    RETIRED.iter().rev().find(|&&s| s <= protocol).copied()
}

/// **The state a snapshot of `shape` holds, in this build's shape**: the
/// payload decoded with the types `shape` was written with, then converted a
/// shape at a time. Refused for a shape this build does not convert, or one
/// ahead of it.
pub fn read(shape: u32, payload: &[u8]) -> Result<State, CodecError> {
    match shape {
        STATE_SHAPE_STAMP => codec::decode(payload),
        16 => Ok(codec::decode::<s16::State>(payload)?.into_next().into_next().into_next()),
        17 => Ok(codec::decode::<s17::State>(payload)?.into_next().into_next()),
        20 => Ok(codec::decode::<s20::State>(payload)?.into_next()),
        _ => Err(CodecError(format!(
            "no converter reads the state shape of protocol {shape}: this build reads the shape of protocol \
             {STATE_SHAPE_STAMP} and converts from protocol {} on",
            RETIRED.first().copied().unwrap_or(STATE_SHAPE_STAMP)
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every stamp from the oldest retired shape on names a shape, and none
    /// below it does.
    #[test]
    fn every_stamp_from_the_oldest_retired_shape_names_its_shape() {
        assert_eq!(shape_of(15), None, "below the oldest retired shape: re-founded");
        assert_eq!(shape_of(16), Some(16));
        assert_eq!(shape_of(17), Some(17));
        assert_eq!(shape_of(19), Some(17), "a shape holds every stamp from it to the next");
        assert_eq!(shape_of(20), Some(20));
        assert_eq!(shape_of(24), Some(20));
        assert_eq!(shape_of(25), Some(STATE_SHAPE_STAMP));
        assert_eq!(shape_of(codec::PROTOCOL_VERSION), Some(STATE_SHAPE_STAMP));
        assert_eq!(shape_of(codec::PROTOCOL_VERSION + 1), Some(STATE_SHAPE_STAMP));
        assert!(RETIRED.windows(2).all(|w| w[0] < w[1]), "oldest first");
        assert!(RETIRED.iter().all(|&s| s < STATE_SHAPE_STAMP), "every retired shape is behind this build's");
        for &s in RETIRED {
            let refused = read(s, &[]).expect_err("an empty payload").to_string();
            assert!(
                !refused.contains("no converter"),
                "a retired shape has a reader, which refuses the bytes: {refused}"
            );
        }
        let refused = read(15, &[]).expect_err("no converter").to_string();
        assert!(refused.contains("protocol 15") && refused.contains("from protocol 16 on"), "{refused}");
    }
}
