//! **The fuzz targets' regression gate, on a stable compiler.**
//!
//! Every target's body runs over every file committed for it, `seeds/<target>/`
//! (real encodings) and `regressions/<target>/` (minimized inputs that once
//! crashed it), and over a fixed number of deterministic mutations of them: bit
//! flips, truncations, splices, overwrites and insertions drawn from a seeded
//! xorshift, never a clock. A target that panics fails here; so does one with
//! no seed, because a directory that is empty runs nothing and a gate that runs
//! nothing is green for the wrong reason (`seeds/` is written by `just
//! fuzz-seeds`). The committed seeds are held to what they claim: that their
//! target's first decoder takes them (`seeds::accepted`).
//!
//! This is not a fuzz run, and says nothing a fuzz run has not already said:
//! `just fuzz TARGET` is the search; this is what the search found, kept.

use std::path::PathBuf;

use edet_fuzz::seeds;

/// A seeded xorshift, so a mutation is a function of the file and its index.
struct Xorshift(u64);

impl Xorshift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// FNV-1a: the seed of a stream, from a name.
fn fnv(name: &str) -> u64 {
    name.bytes()
        .fold(0xCBF2_9CE4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3))
}

fn directory(kind: &str, target: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(kind).join(target)
}

/// The files of `fuzz/<kind>/<target>/`, by name, with their bytes.
fn files(kind: &str, target: &str) -> Vec<(String, Vec<u8>)> {
    let Ok(read) = std::fs::read_dir(directory(kind, target)) else { return Vec::new() };
    let mut out: Vec<(String, Vec<u8>)> = read
        .map(|e| e.expect("a directory entry"))
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).expect("a readable file")))
        .collect();
    out.sort();
    out
}

/// `count` mutations of `input`, each a function of the stream: a few bits
/// flipped, a cut, a splice with another input, a byte overwritten with an
/// extreme, a run of bytes inserted, a run repeated.
fn mutations(input: &[u8], others: &[&Vec<u8>], rng: &mut Xorshift, count: usize) -> Vec<Vec<u8>> {
    (0..count)
        .map(|_| {
            let mut m = input.to_vec();
            match rng.below(6) {
                0 => {
                    for _ in 0..1 + rng.below(3) {
                        if !m.is_empty() {
                            let at = rng.below(m.len());
                            m[at] ^= 1 << rng.below(8);
                        }
                    }
                }
                1 => m.truncate(rng.below(m.len() + 1)),
                2 => {
                    if let Some(other) = others.get(rng.below(others.len().max(1))) {
                        let (a, b) = (rng.below(m.len() + 1), rng.below(other.len() + 1));
                        m.truncate(a);
                        m.extend_from_slice(&other[b..]);
                    }
                }
                3 => {
                    if !m.is_empty() {
                        let at = rng.below(m.len());
                        m[at] = [0x00, 0xFF, 0x7F, 0x80, 0x01][rng.below(5)];
                    }
                }
                4 => {
                    let at = rng.below(m.len() + 1);
                    let run: Vec<u8> = (0..1 + rng.below(8)).map(|_| rng.next() as u8).collect();
                    m.splice(at..at, run);
                }
                _ => {
                    if !m.is_empty() {
                        let from = rng.below(m.len());
                        let len = 1 + rng.below(m.len() - from);
                        let run = m[from..from + len].to_vec();
                        m.splice(from..from, run);
                    }
                }
            }
            m
        })
        .collect()
}

/// Run `target` over its committed files and `per_file` mutations of each.
fn gate(target: &str, per_file: usize) {
    let body = edet_fuzz::TARGETS
        .iter()
        .find(|t| t.0 == target)
        .unwrap_or_else(|| panic!("{target} is not a target"))
        .1;
    let seeded = files("seeds", target);
    assert!(
        !seeded.is_empty(),
        "fuzz/seeds/{target} holds no file: the gate would run nothing (write them with `just fuzz-seeds`)"
    );
    let regressions = files("regressions", target);
    let all: Vec<&Vec<u8>> = seeded.iter().chain(&regressions).map(|f| &f.1).collect();
    let mut rng = Xorshift(fnv(target) | 1);
    let mut ran = 0;
    for (name, bytes) in seeded.iter().chain(&regressions) {
        let run = std::panic::catch_unwind(|| body(bytes));
        assert!(run.is_ok(), "{target} panics on the committed input {name}");
        ran += 1;
        for (i, m) in mutations(bytes, &all, &mut rng, per_file).iter().enumerate() {
            let run = std::panic::catch_unwind(|| body(m));
            assert!(run.is_ok(), "{target} panics on mutation {i} of {name}: {m:02x?}");
            ran += 1;
        }
    }
    assert_eq!(ran, (seeded.len() + regressions.len()) * (per_file + 1), "every input and every mutation ran");
}

/// A test for each target, with the mutations it can afford in a debug build.
macro_rules! targets {
    ($($name:ident: $per_file:expr),* $(,)?) => {
        $(
            #[test]
            fn $name() {
                gate(stringify!($name), $per_file);
            }
        )*

        /// The list above is the list the crate runs: a target added to one and
        /// not the other fails here.
        #[test]
        fn every_target_has_its_gate() {
            let gated = [$(stringify!($name)),*];
            let named: Vec<&str> = edet_fuzz::TARGETS.iter().map(|t| t.0).collect();
            assert_eq!(gated.to_vec(), named, "the gate and the crate name different targets");
        }
    };
}

targets! {
    block_decode: 200,
    tx_json: 200,
    state_decode: 40,
    engine_codec: 100,
    apply_sequence: 16,
    apply_structured: 8,
    corridor: 60,
    sealed_open: 150,
    viewer_credential: 150,
    pass_bytes: 200,
}

/// The seeds are what they claim to be: real encodings their target takes.
#[test]
fn the_seeds_are_real_encodings_their_target_accepts() {
    for (target, _) in edet_fuzz::TARGETS {
        for (name, bytes) in files("seeds", target) {
            assert!(
                seeds::accepted(target, &bytes),
                "fuzz/seeds/{target}/{name} is not taken by the decoder it seeds (`just fuzz-seeds` writes them anew)"
            );
        }
    }
}

// ------------------------------------------------------------- findings --

/// A reproducer of what the fuzz found and the tree has not fixed
/// (`edet_fuzz::FINDINGS`): the body that asks the property of everything
/// still fails it. A finding that stops failing is fixed, and the reproducer
/// belongs in `regressions/`, where the gate holds it. None is open.
#[allow(dead_code)]
fn finding(target: &str, name: &str) {
    let body = edet_fuzz::FINDINGS
        .iter()
        .find(|f| f.0 == target)
        .unwrap_or_else(|| panic!("{target} has no finding"))
        .1;
    let path = directory("findings", target).join(name);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let run = std::panic::catch_unwind(|| body(&bytes));
    assert!(run.is_err(), "findings/{target}/{name} no longer fails: it is fixed, so move it to regressions/{target}/");
}

/// **The findings are held out of the property, not out of the gate**: the
/// target the gate runs takes every reproducer without a panic, and there is
/// one for every finding the crate names.
#[test]
fn the_targets_the_gate_runs_take_every_finding() {
    for (target, _) in edet_fuzz::FINDINGS {
        let found = files("findings", target);
        assert!(!found.is_empty(), "findings/{target} holds no reproducer of the finding {target} names");
        let body = edet_fuzz::TARGETS.iter().find(|t| t.0 == *target).expect("a target").1;
        for (name, bytes) in found {
            let run = std::panic::catch_unwind(|| body(&bytes));
            assert!(run.is_ok(), "{target} panics on findings/{target}/{name}, which it holds out of its property");
        }
    }
}

/// **The sequence target's inputs reach `apply`**: over the committed seeds,
/// a fair share of the transactions are accepted, more are refused by a named
/// error, some are kept out of a block by its rules and the clock moves. A
/// target whose steps were all screened or all refused would pass the gate
/// having run nothing of the transition function.
#[test]
fn the_sequence_seeds_reach_the_transition_function() {
    let mut total = edet_fuzz::sequence::Reach::default();
    for (_, bytes) in files("seeds", "apply_sequence") {
        total += edet_fuzz::sequence::apply_sequence_reach(&bytes);
    }
    assert!(
        total.accepted >= 30 && total.refused >= 100 && total.screened >= 10 && total.advanced >= 10,
        "the seeds reach little of the transition function: {total:?}"
    );
}

/// **The structured target's inputs reach the generator's whole mix**: over the
/// committed seeds a fair share of the transactions are accepted, more are
/// refused by a named error, the chain runs to a default, a levy and a
/// re-denomination, and some recourse scene is built. A target whose bytes were
/// all spent on refusals would pass the gate having run nothing of the crank.
#[test]
fn the_structured_seeds_reach_the_generators_mix() {
    let (mut accepted, mut refused, mut redenominations, mut breadth) = (0, 0, 0, 0);
    let mut reached = [0u64; 3];
    let facts = ["defaulted", "lent", "leg pair"];
    for (_, bytes) in files("seeds", "apply_structured") {
        let tally = edet_fuzz::structured::apply_structured_reach(&bytes);
        accepted += tally.accepted();
        refused += tally.refused();
        redenominations += tally.redenominations;
        breadth = breadth.max(tally.breadth());
        for (sum, fact) in reached.iter_mut().zip(facts) {
            *sum += tally.reached(fact);
        }
    }
    assert!(
        accepted >= 250 && refused >= 500 && redenominations >= 1 && reached.iter().all(|&rows| rows > 0),
        "the seeds reach little of the generator's mix: {accepted} accepted, {refused} refused, \
         {redenominations} re-denominations, {facts:?} reached {reached:?}"
    );
    assert!(breadth >= 12, "no seed drives the crank into as many states as a seeded run does: {breadth}");
}

/// **A recorded stream replays the run it recorded**: the input `record` writes
/// for a seeded run, played by the byte entropy, is the run, step for step, so
/// its tally is the seeded run's. A decode that read a draw differently from
/// how it was written would move the first choice it read and every one after.
#[test]
fn a_recorded_seed_replays_its_seeded_run() {
    let mut checked = 0;
    for index in 0..4u64 {
        let Some((bytes, seeded)) = edet_fuzz::structured::record(index) else { continue };
        let replayed = edet_fuzz::structured::apply_structured_reach(&bytes);
        assert_eq!(replayed, seeded, "the input recorded for seed {index} plays another run");
        checked += 1;
    }
    assert!(checked >= 2, "too few recorded seeds fit the input to say the replay is exact");
}
