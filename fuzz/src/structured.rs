//! **The deterministic adversarial generator, driven by coverage-guided
//! bytes**: the weighted mix of sane, boundary and malformed fields for every
//! `Tx` variant, the crank acts between them, the ceremonies, rings and panels,
//! the recourse shapes and the two trace invariants of
//! `crates/state/tests/fuzz.rs`, with libFuzzer's bytes in place of a seeded
//! stream. `edet_swarm::adversary` is that one generator, written over
//! `Entropy`; the state suite draws it from `Rng` and this target from
//! [`Bytes`], so coverage steers the hand-weighted mix rather than a derived
//! `Arbitrary` shape (`apply_sequence`, which this does not replace: its
//! transactions are folded onto the community from any bytes, and it reaches
//! the corridor, which the generator draws no partner for).
//!
//! # The claim
//!
//! The same the state suite makes, nothing weaker: no input panics `apply`,
//! the driver's gate lockstep, the epoch crank or the audit; the cold audit is
//! `Ok` after every step; the two traces hold. Anything else is not a crash.
//!
//! # How a byte becomes a draw
//!
//! - `below(n)` reads the fewest bytes that cover `0..n` (none for `n` of one),
//!   big-endian, modulo `n` (`Unstructured::int_in_range`), so a weight table
//!   costs one byte and a mutation of one byte moves one choice.
//! - `chance(p)` reads one byte and is true below `p * 256`, so `0` is every
//!   chance taken: the all-zero input is the sane path, a run of near-valid
//!   traffic. A chance of one draws nothing and one of nothing draws nothing.
//! - `unit()` reads the eight bytes `Rng::unit` draws from, so the two sources
//!   agree on every value a recorded stream names.
//!
//! **Bytes that run out stop the run, and draw nothing after.** The alphabet's
//! stream is `spent` when it holds no byte, which the run checks before every
//! step: a run never plays on in zeros, and every step it took read some input.
//! In a step that has begun, a draw past the end reads zeros, except a `chance`,
//! which is false: zeros would take every chance, and a stream that ran dry in
//! the shapes would fire one every step.
//!
//! # The second stream
//!
//! The generator draws the recourse shapes from a stream of its own, so the
//! alphabet's draw is the same whether or not a shape fires on a step. A seeded
//! run derives the second from the index; a byte input has no index, so **the
//! last eighth of the input, at most [`SHAPE_BYTES`], is the shapes' stream and
//! the rest the alphabet's** ([`split`]). The tail is anchored at the end and
//! its size is fixed once the input is long, so a byte inserted, erased or
//! changed in the alphabet's part does not move a shape, nor a change in the
//! tail move a step. The shapes stream needs about a byte a step and fifty a
//! shape; [`SHAPE_BYTES`] covers [`MAX_STEPS`] steps of a run that fires several.
//!
//! The scene a run starts from is founded once a thread for each regime of the
//! run-down and the levy and copied, as `apply_sequence` does, so an input
//! costs its steps and not the founding.
//!
//! # Seeds
//!
//! `seeds/apply_structured/` holds the streams of a few seeded runs, recorded
//! ([`record`]): every draw an `Rng` run makes is written as the bytes that
//! decode to it, so the input replays the very run (`tests/corpus.rs` holds the
//! replay to the seeded run's tally). A fuzz run starts from real, deep
//! scenes and mutates them; it is not asked to find a founding, a trade and a
//! default out of zeros.
//!
//! `EDET_FUZZ_TRACE=1` prints each envelope and its outcome, as the state suite
//! does (`just fuzz-replay apply_structured FILE`).

use std::cell::RefCell;

use arbitrary::Unstructured;

use edet_swarm::adversary::{founded, streams, Fuzz, Tally};
use edet_swarm::driver::Driver;
use edet_swarm::rng::{Entropy, Rng};

/// The steps one input takes at most. A step is a transaction or a crank act,
/// each followed by the whole audit, so this bounds an execution to tens of
/// milliseconds.
pub const MAX_STEPS: usize = 100;

/// The most of an input the shapes' stream takes, from its end.
pub const SHAPE_BYTES: usize = 512;

/// The run's name: the index the generator keys its minted keys with.
const RUN: u64 = 0;

/// **An entropy over a fuzzer's bytes**, `arbitrary::Unstructured` underneath.
pub struct Bytes<'a>(Unstructured<'a>);

impl<'a> Bytes<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Bytes(Unstructured::new(data))
    }

    /// `N` bytes, zeros past the end.
    fn array<const N: usize>(&mut self) -> [u8; N] {
        let mut bytes = [0u8; N];
        let _ = self.0.fill_buffer(&mut bytes);
        bytes
    }
}

impl Entropy for Bytes<'_> {
    fn next(&mut self) -> u64 {
        u64::from_be_bytes(self.array())
    }

    fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            return 0;
        }
        self.0.int_in_range(0..=n - 1).unwrap_or(0)
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn chance(&mut self, p: f64) -> bool {
        if p.is_nan() || p <= 0.0 {
            return false;
        }
        if p >= 1.0 {
            return true;
        }
        // Zeros would take the chance, so none is taken where there is no byte.
        if self.0.is_empty() {
            return false;
        }
        f64::from(self.array::<1>()[0]) < p * 256.0
    }

    fn spent(&self) -> bool {
        self.0.is_empty()
    }
}

/// The alphabet's bytes and the shapes': the input less its last eighth, at most
/// [`SHAPE_BYTES`] of it, and that tail.
pub fn split(data: &[u8]) -> (&[u8], &[u8]) {
    let tail = SHAPE_BYTES.min(data.len() / 8);
    data.split_at(data.len() - tail)
}

thread_local! {
    /// The scene, founded once a thread for each regime of the run-down and the
    /// levy, and copied to start a run.
    static SCENES: RefCell<[Option<Driver>; 2]> = const { RefCell::new([None, None]) };
}

/// A fresh run of the scene the generator founds for `lapse`, audited after
/// every transition and stopping the process on a violation.
fn scene(lapse: bool) -> Driver {
    SCENES.with(|cell| {
        let mut scenes = cell.borrow_mut();
        scenes[usize::from(lapse)]
            .get_or_insert_with(|| founded(lapse))
            .clone_for_control()
    })
}

/// Whether a run prints each envelope and its outcome (`EDET_FUZZ_TRACE`),
/// which is how a crash is read.
fn tracing() -> bool {
    thread_local! { static ON: bool = std::env::var_os("EDET_FUZZ_TRACE").is_some(); }
    ON.with(|on| *on)
}

/// **`apply` refuses or accepts; it never panics, and the audit and the traces
/// stay green.** Any violation, and any panic, is a crash; a refusal is not.
pub fn apply_structured(data: &[u8]) {
    let _ = apply_structured_reach(data);
}

/// `apply_structured`, and what its steps came to.
pub fn apply_structured_reach(data: &[u8]) -> Tally {
    let (alphabet, shapes) = split(data);
    let mut run = Fuzz::start(RUN, Bytes::new(alphabet), Bytes::new(shapes), scene);
    if tracing() {
        run = run.verbose();
    }
    let mut tally = Tally::default();
    run.play(MAX_STEPS, &mut tally);
    tally
}

// ---------------------------------------------------------------- recording --

/// An entropy that draws from an `Rng` and writes the bytes [`Bytes`] reads
/// back as the same draws.
struct Recorder {
    rng: Rng,
    bytes: Vec<u8>,
}

impl Recorder {
    fn new(rng: Rng) -> Self {
        Recorder { rng, bytes: Vec::new() }
    }
}

impl Entropy for Recorder {
    fn next(&mut self) -> u64 {
        let v = self.rng.next();
        self.bytes.extend(v.to_be_bytes());
        v
    }

    /// The fewest big-endian bytes that cover `0..n`, as `int_in_range` reads
    /// them: the value itself, since it is below `n`.
    fn below(&mut self, n: u64) -> u64 {
        let v = self.rng.below(n);
        if n > 1 {
            let width = (64 - (n - 1).leading_zeros()).div_ceil(8) as usize;
            self.bytes.extend(&v.to_be_bytes()[8 - width..]);
        }
        v
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Zero takes the chance and 255 refuses it, for any `p` that is neither
    /// certain nor impossible and below 255/256.
    fn chance(&mut self, p: f64) -> bool {
        let taken = self.rng.chance(p);
        if p > 0.0 && p < 1.0 {
            assert!(p <= 255.0 / 256.0, "a chance of {p} is not told apart from certain by one byte");
            self.bytes.push(if taken { 0 } else { 255 });
        }
        taken
    }
}

/// What seeded run `index` draws, as an input [`apply_structured`] replays, and
/// the tally of that run. `None` where the shapes' stream outgrows
/// [`SHAPE_BYTES`] and would not be read back in full.
///
/// The input is padded to the length at which [`split`] gives the shapes exactly
/// [`SHAPE_BYTES`]: the tail with bytes that refuse every chance, the front with
/// the same, neither read by the run that was recorded. **The front takes one
/// such byte at least**: a run whose last steps are shapes reads nothing of the
/// alphabet there, and a replay that found the alphabet spent before them would
/// stop where the recorded run went on.
pub fn record(index: u64) -> Option<(Vec<u8>, Tally)> {
    let (rng, shapes) = streams(index);
    let mut run = Fuzz::start(RUN, Recorder::new(rng), Recorder::new(shapes), founded);
    let mut tally = Tally::default();
    run.play(MAX_STEPS, &mut tally);
    let (alphabet, shapes) = run.into_streams();
    let (mut front, mut tail) = (alphabet.bytes, shapes.bytes);
    if tail.len() > SHAPE_BYTES {
        return None;
    }
    tail.resize(SHAPE_BYTES, 0xFF);
    front.resize((front.len() + 1).max(7 * SHAPE_BYTES), 0xFF);
    debug_assert_eq!(split(&[front.as_slice(), tail.as_slice()].concat()).1.len(), SHAPE_BYTES);
    front.extend(tail);
    Some((front, tally))
}
