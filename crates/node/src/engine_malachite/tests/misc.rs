//! Tests of the pace of proposing: empty blocks wait, full ones do not, and the wait stays
//! inside the timeout.

use std::time::Duration;

use crate::engine_malachite::{parent_arrived_by_sync, propose_delay, EMPTY_BLOCK_INTERVAL};

/// What paces an empty block, and what must never be paced.
///
/// The defect: nothing did. A validator with nobody to wait for committed
/// as fast as the CPU allowed — 1.87M heights and 500 MB of store in 26
/// minutes solo, and on a phone a store past 86 MB at 116% CPU, every
/// block of it recording that nothing had happened. A block with no
/// transactions cannot change anything the ledger keeps within the same
/// second: the epoch is the only other thing a block advances, and
/// `begin_block` is idempotent within a wall-clock second.
///
/// Pure, so this asserts the RULE rather than racing a clock — a timing
/// test for this would be the loaded box it exists to avoid.
#[test]
fn empty_blocks_are_paced_and_full_ones_never_are() {
    let timeout = Duration::from_secs(3);

    // A block that carries transactions goes out now, however recently
    // the last one did. Latency for real work is the point.
    assert_eq!(propose_delay(true, false, Duration::ZERO, timeout, EMPTY_BLOCK_INTERVAL), Duration::ZERO);
    assert_eq!(propose_delay(true, false, Duration::from_millis(1), timeout, EMPTY_BLOCK_INTERVAL), Duration::ZERO);

    // An empty block waits out the remainder of the interval.
    assert_eq!(propose_delay(false, false, Duration::ZERO, timeout, EMPTY_BLOCK_INTERVAL), EMPTY_BLOCK_INTERVAL);
    assert_eq!(
        propose_delay(false, false, Duration::from_millis(600), timeout, EMPTY_BLOCK_INTERVAL),
        Duration::from_millis(400)
    );

    // ...and once the interval has passed, not at all — so the epoch
    // catch-up on a fresh chain (whose blocks are all empty) still gets
    // one block per second, which is all it can use.
    assert_eq!(propose_delay(false, false, EMPTY_BLOCK_INTERVAL, timeout, EMPTY_BLOCK_INTERVAL), Duration::ZERO);
    assert_eq!(propose_delay(false, false, Duration::from_secs(30), timeout, EMPTY_BLOCK_INTERVAL), Duration::ZERO);
}

/// **A node catching up proposes without the wait.** The wait sits in the
/// app loop, so at each height a syncing node led it held the next synced
/// value back: a validator rejoining four gained 4.0 blocks a second against
/// the others' 0.55, and at least 435 with the wait off on it alone. Which
/// heights: the one above a value sync handed the app, never one above a
/// value consensus decided here.
///
/// Mutation that bites: drop `parent_synced` from `propose_delay`, or read the
/// synced height off by one.
#[test]
fn a_node_catching_up_proposes_without_the_wait() {
    let timeout = Duration::from_secs(3);
    assert_eq!(propose_delay(false, true, Duration::ZERO, timeout, EMPTY_BLOCK_INTERVAL), Duration::ZERO);
    assert_eq!(propose_delay(false, true, Duration::from_millis(600), timeout, EMPTY_BLOCK_INTERVAL), Duration::ZERO);

    // Synced up to 151: height 152 is above a synced value, and so is the
    // height sync is still filling; 153 is above what consensus decided.
    assert!(parent_arrived_by_sync(151, 152));
    assert!(parent_arrived_by_sync(151, 151));
    assert!(!parent_arrived_by_sync(151, 153));
    // Nothing synced yet: no height is.
    assert!(!parent_arrived_by_sync(0, 1));
    assert!(!parent_arrived_by_sync(0, 0));
}

/// The wait must never cost this node its own proposal slot.
///
/// `GetValue` carries the maximum time consensus will wait for a value;
/// a proposer that overruns it hands the round to the next proposer,
/// which is a worse outcome than the fast empty block being avoided.
#[test]
fn the_wait_stays_well_inside_the_timeout_consensus_allows() {
    for timeout_ms in [50u64, 200, 1000, 3000] {
        let timeout = Duration::from_millis(timeout_ms);
        let waited = propose_delay(false, false, Duration::ZERO, timeout, EMPTY_BLOCK_INTERVAL);
        assert!(
            waited * 2 <= timeout,
            "waiting {waited:?} of a {timeout:?} budget leaves no margin to build and stream the block"
        );
    }
}
