//! **`apply` refuses or accepts; it never panics.** A deterministic
//! adversarial fuzz of the commit path: all sixteen `Tx` variants, every field
//! drawn from a weighted mix of sane, boundary and malformed values, driven
//! through the one driver from a founded, trading community, with the whole
//! audit after every step.
//!
//! **The generator is not in this file.** It is `edet_swarm::adversary`
//! (`Fuzz`), written once over `Entropy`: this suite draws it from `Rng`, a
//! stream seeded by an index, and `fuzz/` (`apply_structured`) draws the same
//! generator from a fuzzer's bytes, so coverage guides the mix a seed draws.
//! What stays here is the seeds, the steps and the tally.
//!
//! A Byzantine proposer can put any encodable `Tx` into a block. The node's
//! ingress — mempool dedup, the bond screen, `names_issued_ids` — guards the
//! honest proposer's mempool, not the block, so whatever a proposer encoded
//! reaches `apply` on every validator at the same height. The workspace builds
//! with `overflow-checks = true` in release, so a panic there is a chain-wide
//! fail-stop every replica takes at once. The transition function's contract
//! is therefore total: a named `Error` or an accepted write, on every input,
//! and the book consistent after either.
//!
//! **What it measures**: that no input panics the commit path — the envelope
//! checks, the bond gate and its memo (held equal by `Driver` before every
//! write), dispatch, and the epoch crank `begin_block` runs — and that the
//! audit's verdict is `Ok` after every step, accepted or refused. `Driver` runs
//! the conserved-flow witness, the cold and cached audits and the cached root
//! after every call; the harness asks the cold audit once more itself, so the
//! verdict it asserts carries the seed and the step.
//!
//! Single transactions alone would leave the crank idle, so the run
//! interleaves acts that build each path's precondition: the chain running a
//! day, a few, a term or a year, a block a day, which run decay, the sweep,
//! the levy, the hand-back, the run-down and row retirement over whatever the
//! fuzz wrote; the chain halted for many thousands of days, which pauses the
//! ledger (`State::pauses`); a block clock rewound, after which the next block
//! climbs as a fresh chain's do, many epochs in one sweep; and a block at the
//! end of time, on a copy, since past it the ledger opens no day again; ceremonies the seed carries, mostly re-denominations inside the
//! band, so `rescale` runs under that book; standing renewed by round trips;
//! rings of IOUs falling due together, for the netting; panels whose arbiters
//! all attest, for the award; and a member writing past its bond one epoch a
//! block, for the forfeiture. On 1.5% of steps (`SHAPE_CHANCE`), drawn from a
//! stream of its own so the alphabet's draw is the same either way, a
//! recourse shape instead (`adversary::Fuzz::shape`): a seed member buying from its own
//! defaulter on an IOU, so a payment to the defaulter meets a ring through
//! the piece; a holder of negative debt paying into a defaulter's pieces; and
//! a cent-sized cover over two routes followed by a downward re-denomination
//! inside its leg's term, so the levy lends a leg beside a piece that holds
//! nothing. The tally printed at the end says what a run reached, by variant
//! and by refusal code, and which rows the crank drove into which state.
//!
//! **Two trace invariants beside the audit**, since the audit reads one state
//! and these are claims about two (`adversary::Fuzz::trace`, `adversary::Fuzz::trace_lent`): while a
//! leg stands, its piece is never paid further below it — what the defaulter
//! pays on the piece pays the leg as much, and what nets in kind stops at the
//! leg — checked across every write that re-denominates nothing; and a leg the
//! levy lent is paid only by its debtor's receipts, never netted, into the
//! reserve (`recovered`), which rises by that and by what exited creditors
//! were paid and never falls, checked across every write inside an epoch that
//! re-denominates nothing.
//!
//! **What it cannot measure**: economic soundness. A loss landing on the wrong
//! party, a refusal under the wrong code, a write priced at the wrong rate:
//! each passes here as long as the book stays consistent and nothing panics.
//! Fields are drawn independently, so a property that needs a long, particular
//! sequence stays the business of the suites that pin attacks
//! (`adversarial.rs`, `bonds.rs`, `governance.rs`). A green run says these
//! seeds found nothing, and no more.
//!
//! **Reproduction.** Every application prints its seed index, its step and the
//! envelope (the `Tx` by `Debug`) before it runs, and its outcome after, so the
//! last lines of a red run name the transaction; a run is a pure function of
//! its seed index. `EDET_FUZZ_SEEDS` is a count (`64`, meaning `0..64`) or a
//! range (`1200..1300`) of seed indices, default `0..32`; `EDET_FUZZ_STEPS` is
//! the steps each seed takes, default 400. The default is sized for the
//! workspace run under the plain dev profile; longer runs go out of band:
//!
//! ```text
//! EDET_FUZZ_SEEDS=0..4096 EDET_FUZZ_STEPS=2000 cargo nextest run -p edet-state --test fuzz
//! EDET_FUZZ_SEEDS=17..18 cargo nextest run -p edet-state --test fuzz --no-capture
//! ```
//!
//! **Mutations that bite** — each turns this harness red:
//!
//! - `apply::member` answering by index, `Ok(&state.members[&id])`, rather than
//!   `ET-MEM-001`: the first unknown member id a proposer names panics the
//!   commit path.
//! - `set_consensus_key` without its proof check AND its `key_is_claimed`
//!   refusal: a member key registered as a consensus key, and the audit's
//!   clause that the two namespaces never meet refuses the block. Either alone
//!   is held by the other: the run holds no secret for a member key and
//!   cannot prove it.
//! - `retire_empty_rows` without naming the two ends of every stake edge: the
//!   sweep retires a row a stake still names, and invariant 3 refuses the
//!   crank. No transaction is involved; only a run that ages its book a year
//!   past a trade reaches it.
//! - `sale::receive` forwarding a piece's payment with no leg to pay first:
//!   the trace invariant fails at seed 0, a payment into a ring through a
//!   piece curing the piece below its leg.
//! - `sale::receive` sending what a leg owed back to the levy is paid on to
//!   its creditor, the seed member itself, rather than to `recovered`: the
//!   second trace fails at seed 0, a lent leg paid down while `recovered`
//!   does not move.

use edet_swarm::adversary::{Fuzz, Tally};

/// Seed indices a default run covers, and the steps each one takes.
const SEEDS: u64 = 32;
const STEPS: usize = 400;

fn seeds() -> std::ops::Range<u64> {
    let Ok(s) = std::env::var("EDET_FUZZ_SEEDS") else { return 0..SEEDS };
    let parse = |x: &str| x.trim().parse::<u64>().expect("EDET_FUZZ_SEEDS is a count or a range a..b");
    match s.split_once("..") {
        Some((a, b)) => parse(a)..parse(b),
        None => 0..parse(&s),
    }
}

fn steps() -> usize {
    std::env::var("EDET_FUZZ_STEPS")
        .map(|s| s.trim().parse().expect("EDET_FUZZ_STEPS is a count"))
        .unwrap_or(STEPS)
}

/// One seed's run: `steps` steps of the weighted mix, every outcome on the
/// tally, the audit asked after each, every envelope printed.
fn run(index: u64, steps: usize, tally: &mut Tally) {
    Fuzz::seeded(index).verbose().play(steps, tally);
}

/// **Every transaction a proposer can encode is refused with a named code or
/// accepted, and the audit is green after each.** Nothing is skipped: a panic
/// anywhere, in the gate lockstep, in dispatch, in the crank or in the audit,
/// fails the run where it happens, its envelope the last line printed.
#[test]
fn apply_refuses_or_accepts_every_malformed_transaction_and_the_audit_stays_green() {
    let mut tally = Tally::default();
    let steps = steps();
    for index in seeds() {
        run(index, steps, &mut tally);
    }
    tally.print();
}

/// **The seeds that found a halt, pinned.** Each once left a state the audit
/// or the conserved-flow witness refused after a lawful re-denomination: a
/// pooled hold floored arc by arc that stopped being a flow (30, and the
/// witness-only 36, 53, 170, 220, 232, with 46 and 133 meeting the damage
/// later, at a sale and at a crank), and a one-unit piece whose hold floored
/// to nothing beside the leg the levy then met (35, 181). Outside the default
/// range, so they are run by name at the default steps.
///
/// Mutation that bites: floor a hold arc by arc in `rescale_held`, and seed
/// 35 is red at step 126.
#[test]
fn the_seeds_that_found_a_re_denomination_halt_stay_green() {
    let mut tally = Tally::default();
    for index in [30u64, 35, 36, 46, 53, 133, 170, 181, 220, 232] {
        run(index, STEPS, &mut tally);
    }
    tally.print();
}
