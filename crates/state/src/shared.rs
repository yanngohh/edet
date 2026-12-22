//! **A row shared between copies of the ledger until one of them writes it.**
//!
//! A node copies the whole ledger to serve reads off its lock
//! (`NodeCore::generation_copy`) and to run a proposal before it proposes it
//! (`Replica::parent`), and a copy that duplicates every row costs a pass over
//! the ledger under the lock: at 500,000 members the member rows were most of
//! it. A row held here is copied as a pointer, and the copy that writes it
//! first takes a row of its own (`Arc::make_mut`), so a copy costs the map's
//! nodes and every write after it costs the row it writes.
//!
//! **Nothing about the row changes**: it reads, compares, prints, encodes and
//! decodes as the row itself, so the snapshot's bytes, the root's leaves and
//! the shape's descriptor are the row's. Two copies never share a write: a
//! `&mut` to the row is the row's own once it is taken.

use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A row shared between copies of the ledger until one writes it (the module
/// note).
#[derive(Default)]
pub struct Shared<T>(Arc<T>);

impl<T> Shared<T> {
    pub fn new(row: T) -> Self {
        Shared(Arc::new(row))
    }
}

impl<T: Clone> Shared<T> {
    /// The row itself, copied only where another copy of the ledger still
    /// holds it.
    pub fn into_inner(self) -> T {
        Arc::try_unwrap(self.0).unwrap_or_else(|held| (*held).clone())
    }
}

impl<T> From<T> for Shared<T> {
    fn from(row: T) -> Self {
        Shared::new(row)
    }
}

/// A pointer, not a row: what makes a copy of the ledger cheap.
impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Shared(Arc::clone(&self.0))
    }
}

impl<T> Deref for Shared<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

/// **The write that parts two copies**: where another copy still holds the
/// row, this one takes a copy of its own first, so a write lands on this
/// copy's row alone.
impl<T: Clone> DerefMut for Shared<T> {
    fn deref_mut(&mut self) -> &mut T {
        Arc::make_mut(&mut self.0)
    }
}

impl<T: PartialEq> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || *self.0 == *other.0
    }
}

impl<T: Eq> Eq for Shared<T> {}

impl<T: std::fmt::Debug> std::fmt::Debug for Shared<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Encoded as the row: a snapshot carries rows, not pointers.
impl<T: Serialize> Serialize for Shared<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(s)
    }
}

/// Decoded as the row, so the shape's descriptor is the row's
/// (`tests/shape.rs`).
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Shared<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        T::deserialize(d).map(Shared::new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A copy shares every row until it writes one, and a write lands on
    /// the writer's copy alone.**
    ///
    /// Mutation that bites: a `clone` that copies the row fails the first
    /// assertion; a write through the shared pointer fails the second.
    #[test]
    fn a_write_parts_two_copies_and_touches_one() {
        let a = Shared::new(vec![1u64]);
        let mut b = a.clone();
        assert!(Arc::ptr_eq(&a.0, &b.0), "a copy is a pointer");
        b.push(2);
        assert_eq!(*a, vec![1], "the other copy keeps its row");
        assert_eq!(*b, vec![1, 2]);
        assert!(!Arc::ptr_eq(&a.0, &b.0), "the writer took a row of its own");
        let mut only = Shared::new(vec![7u64]);
        let at = Arc::as_ptr(&only.0);
        only.push(8);
        assert_eq!(Arc::as_ptr(&only.0), at, "a row nobody else holds is written in place");
    }

    /// **Encoded and decoded as the row**: the snapshot's bytes do not move.
    #[test]
    fn it_encodes_as_the_row() {
        let row = (3u64, vec![5u8, 6]);
        let bytes = crate::codec::encode(&Shared::new(row.clone())).expect("encode");
        assert_eq!(bytes, crate::codec::encode(&row).expect("encode the row"));
        let back: Shared<(u64, Vec<u8>)> = crate::codec::decode(&bytes).expect("decode");
        assert_eq!(*back, row);
    }
}
