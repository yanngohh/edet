//! **The state's shape, pinned, and every retired shape held to the build
//! that wrote it** (`edet_state::shape`).
//!
//! The descriptor is what `serde-reflection` traces off the types: every
//! container the snapshot holds, its fields in order and its variants by
//! index, which is everything the consensus encoding reads (it carries no
//! names, so a rename moves the descriptor and not a byte, and is only
//! re-pinned). `shapes/<stamp>.json` holds one per shape: the current one,
//! pinned by `just shape-pin` off this tree, and each retired one, traced off
//! the real build of that stamp and never re-pinned.

use std::path::PathBuf;

use edet_state::codec::{encode, STATE_SHAPE_STAMP};
use edet_state::shape::{self, s16, s17, s20, RETIRED};
use serde::de::DeserializeOwned;
use serde_reflection::{ContainerFormat, Registry, Samples, Tracer, TracerConfig};

fn pinned(stamp: u32) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("shapes")
        .join(format!("{stamp}.json"))
}

/// The descriptor of `T`. Every enum inside the state is traced by name
/// first: the tracer meets one variant of a nested enum per pass, and an enum
/// missing here comes back named (`MissingVariants`), to be added.
fn trace<T: DeserializeOwned>() -> Registry {
    use edet_state::types::*;
    let mut tracer = Tracer::new(TracerConfig::default());
    let samples = Samples::new();
    macro_rules! each {
        ($($ty:ty),* $(,)?) => {
            $( tracer.trace_type::<$ty>(&samples).unwrap_or_else(|e| panic!("tracing {}: {e:?}", stringify!($ty))); )*
        };
    }
    each!(ContractStatus, CorridorStatus, MemberStatus, Owed, ParamKey, ProposalKind, SendStatus);
    tracer
        .trace_type::<T>(&samples)
        .unwrap_or_else(|e| panic!("tracing the state: {e:?}"));
    tracer
        .registry()
        .unwrap_or_else(|e| panic!("an enum in the state is not traced by name in `trace`: {e:?}"))
}

fn read_pinned(stamp: u32) -> Registry {
    let path = pinned(stamp);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// **Whether a frozen shape reads every byte string the real one wrote, the
/// same way**: every container of the real shape is in the frozen one with the
/// same format, except that an enum may carry variants past the real one's,
/// appended (a byte string of the old enum names none of them). Each
/// difference, named.
fn reads_as_written(real: &Registry, frozen: &Registry) -> Vec<String> {
    let mut out = Vec::new();
    for (name, format) in real {
        match (format, frozen.get(name)) {
            (_, None) => out.push(format!("{name}: missing from the frozen shape")),
            (ContainerFormat::Enum(real_variants), Some(ContainerFormat::Enum(frozen_variants))) => {
                for (index, variant) in real_variants {
                    if frozen_variants.get(index) != Some(variant) {
                        out.push(format!(
                            "{name}: variant {index} reads {:?}, written {variant:?}",
                            frozen_variants.get(index)
                        ));
                    }
                }
            }
            (written, Some(read)) if written != read => {
                out.push(format!("{name}: reads {read:?}, written {written:?}"))
            }
            _ => {}
        }
    }
    out
}

/// **The state has the shape its stamp names**: the descriptor traced off
/// this tree is the one pinned for `STATE_SHAPE_STAMP`, exactly.
/// `EDET_SHAPE_PIN=1` (`just shape-pin`) writes it instead.
///
/// A difference is a change of the state's shape, which is crossed by a
/// converter only: freeze the shape it changes in `shape::s<STAMP>` (the
/// types it changes and the ones that hold them, copied from this tree as it
/// stood), pin that module's descriptor off the build that wrote it, list the
/// stamp in `shape::RETIRED`, raise `STATE_SHAPE_STAMP` to the protocol, then
/// pin. A rename that moves no byte is only re-pinned.
///
/// Mutation that bites: swap two fields of `Params`; the descriptor differs
/// from the pin.
#[test]
fn the_state_has_the_shape_its_stamp_names() {
    let traced = trace::<edet_state::State>();
    let path = pinned(STATE_SHAPE_STAMP);
    if std::env::var_os("EDET_SHAPE_PIN").is_some() {
        let text = serde_json::to_string_pretty(&traced).expect("the descriptor") + "\n";
        std::fs::write(&path, text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        return;
    }
    let pin = read_pinned(STATE_SHAPE_STAMP);
    let mut diff: Vec<String> = Vec::new();
    for name in pin.keys().chain(traced.keys()).collect::<std::collections::BTreeSet<_>>() {
        if pin.get(name) != traced.get(name) {
            diff.push(format!("{name}:\n  pinned {:?}\n  traced {:?}", pin.get(name), traced.get(name)));
        }
    }
    assert!(
        diff.is_empty(),
        "the state's shape is not the one pinned for protocol {STATE_SHAPE_STAMP} ({}): a change of shape needs \
         the shape before it frozen in `shape`, its converter, its stamp in `shape::RETIRED` and \
         `STATE_SHAPE_STAMP` raised, then `just shape-pin` (a rename that moves no byte is only re-pinned):\n{}",
        path.display(),
        diff.join("\n")
    );
}

/// **Every retired shape reads what its build wrote**: each frozen module's
/// descriptor against the one traced off the real build of its stamp
/// (`shapes/16.json` off protocol 16's, `shapes/17.json` off the build that
/// wrote protocol 19's homes, `shapes/20.json` off the build that wrote
/// protocol 24's). A type the frozen module takes from the next shape,
/// changed since, shows here: freeze it in the module.
///
/// Mutations that bite: swap two fields of `s16::Params`, of `s17::Seat`, or
/// of `s20::Member`; the frozen shape reads another `Params`, `Seat` or
/// `Member`.
#[test]
fn every_retired_shape_reads_what_its_build_wrote() {
    assert_eq!(RETIRED, &[16, 17, 20], "a retired shape listed here has its frozen module traced below");
    for &stamp in RETIRED {
        let frozen = match stamp {
            16 => trace::<s16::State>(),
            17 => trace::<s17::State>(),
            20 => trace::<s20::State>(),
            _ => unreachable!(),
        };
        let diff = reads_as_written(&read_pinned(stamp), &frozen);
        assert!(
            diff.is_empty(),
            "the frozen shape of protocol {stamp} does not read what its build wrote:\n{}",
            diff.join("\n")
        );
    }
    // And no pin stands for a shape that is neither retired nor current.
    let dir = pinned(STATE_SHAPE_STAMP).parent().expect("the directory").to_path_buf();
    for entry in std::fs::read_dir(&dir).expect("the pins") {
        let name = entry.expect("a pin").file_name().into_string().expect("a name");
        let stamp: u32 = name
            .strip_suffix(".json")
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| panic!("{name}"));
        assert!(stamp == STATE_SHAPE_STAMP || RETIRED.contains(&stamp), "a pin for no shape: {name}");
    }
}

/// **The comparison bites both ways it must**: each shape does not read as
/// the one before it (protocol 17's `Params` has φ, protocol 20's `Seat` its
/// window, protocol 25's `Member` its count, its epoch of suspension and its
/// pending exit, and its `Params` the pass life and the cover window), and an
/// appended variant is not a difference while a changed one is.
#[test]
fn the_comparison_tells_an_appended_variant_from_a_changed_shape() {
    let real = read_pinned(16);
    let diff = reads_as_written(&real, &trace::<s17::State>());
    assert!(diff.len() == 1 && diff[0].starts_with("Params:"), "{diff:?}");
    let diff = reads_as_written(&read_pinned(17), &trace::<s20::State>());
    assert!(diff.len() == 1 && diff[0].starts_with("Seat:"), "{diff:?}");
    let diff = reads_as_written(&read_pinned(20), &trace::<edet_state::State>());
    assert!(diff.len() == 2 && diff[0].starts_with("Member:") && diff[1].starts_with("Params:"), "{diff:?}");
    let mut changed = real.clone();
    let Some(ContainerFormat::Enum(variants)) = changed.get_mut("ParamKey") else { panic!("ParamKey is an enum") };
    let first = variants.get_mut(&0).expect("a first variant");
    first.name.push('x');
    assert_eq!(reads_as_written(&changed, &trace::<s16::State>()).len(), 1, "a changed variant is a difference");
}

/// A ledger the swarm ran a season on.
fn a_season() -> edet_state::State {
    use edet_swarm::run::{run_population_state, Run};
    use edet_swarm::Population;
    let cfg = Run::corpus(7, "everything", 60);
    let pop = Population::named("everything").expect("the population");
    let (_, state) = run_population_state(&cfg, &pop, cfg.ticks);
    assert_eq!(state.params.stake_fraction, edet_kernel::constants::STAKE_FRACTION);
    assert!(!state.contracts.is_empty() && !state.proposals.is_empty(), "a ledger with rows and proposals");
    state
}

/// A ledger the swarm ran a season on, with a window open on one seated row
/// whatever the season left (`Seat.stood`), and how many seats and windows it
/// holds.
fn a_season_with_a_window() -> (edet_state::State, usize, usize) {
    let mut state = a_season();
    let seated = state
        .members
        .values()
        .find(|m| m.seat.is_some())
        .map(|m| m.id)
        .expect("a seated row");
    let by = state.members.keys().copied().find(|&id| id != seated).expect("another member");
    let until = state.epoch;
    if let Some(seat) = state.members.get_mut(&seated).and_then(|m| m.seat.as_mut()) {
        seat.stood.get_or_insert(edet_state::types::Stood { by, until, up_to: 1 });
    }
    let seats = state.members.values().filter(|m| m.seat.is_some()).count();
    let windows = state
        .members
        .values()
        .filter(|m| m.seat.as_ref().is_some_and(|s| s.stood.is_some()))
        .count();
    (state, seats, windows)
}

/// `state` with every window closed: what a build of an earlier shape held.
fn without_windows(state: &edet_state::State) -> edet_state::State {
    let mut out = state.clone();
    for m in out.members.values_mut() {
        if let Some(seat) = m.seat.as_mut() {
            seat.stood = None;
        }
    }
    out
}

/// `state` with every count empty, no epoch of suspension kept, no exit
/// pending, no row found empty, no last rotation kept, and the pass life and
/// the cover window at their genesis values: what a build of a shape before
/// protocol 25 held.
fn without_counts(state: &edet_state::State) -> edet_state::State {
    let mut out = state.clone();
    for m in out.members.values_mut() {
        m.count = Default::default();
        m.suspended_at = None;
        m.exit_at = None;
        m.empty_since = None;
        m.last_rotation = None;
    }
    out.params.pass_life = edet_kernel::constants::PASS_LIFE_EPOCHS as f64;
    out.params.cover_window = edet_kernel::constants::COVER_WINDOW_EPOCHS as f64;
    out
}

/// The bytes a protocol-25 build writes that no earlier one wrote: for every
/// member, its count (the settled floor and the map's length, eight each,
/// and twenty-four per recorded stretch: its start, its end, its pass's
/// epoch), its
/// epoch of suspension, its pending exit and the epoch it was found empty in
/// (each an option's tag, and eight more where it holds one), and its last
/// rotation (an option's tag, and where it holds one the epoch, the list's
/// length and thirty-two per key); and the pass life's eight and the cover
/// window's eight.
fn count_bytes(state: &edet_state::State) -> usize {
    let members: usize = state
        .members
        .values()
        .map(|m| {
            16 + 24 * m.count.stretches.len()
                + 1
                + 8 * usize::from(m.suspended_at.is_some())
                + 1
                + 8 * usize::from(m.exit_at.is_some())
                + 1
                + 8 * usize::from(m.empty_since.is_some())
                + 1
                + m.last_rotation.as_ref().map_or(0, |r| 16 + 32 * r.retired.len())
        })
        .sum();
    members + 16
}

/// **A protocol-16 snapshot converts to the state it held**: a ledger the
/// swarm ran a season on, written as a protocol-16 build would have written
/// it, reads back through `shape::read` as the same state (φ at its
/// constant, no window open), byte for byte and root for root, and passes the
/// audit.
///
/// Mutation that bites: `into_next` setting φ to one, or `shape::read`
/// decoding 16 with this build's types; the bytes differ, or do not decode.
#[test]
fn a_protocol_16_snapshot_converts_to_the_state_it_held() {
    let (state, seats, windows) = a_season_with_a_window();
    let held = without_counts(&without_windows(&state));
    let written = encode(&s16::State::from(&state)).expect("the protocol-16 bytes");
    assert_eq!(
        written.len() + 8 + seats + 24 * windows + count_bytes(&state),
        encode(&state).expect("the bytes").len(),
        "16 lacks φ's eight bytes, every seat's window, every member's count, the pass life and the cover window"
    );
    let read = shape::read(16, &written).expect("protocol 16 converts");
    assert_eq!(encode(&read).expect("re-encoded"), encode(&held).expect("the bytes"), "the state it held");
    assert_eq!(
        edet_state::root::state_root(&read).expect("a root"),
        edet_state::root::state_root(&held).expect("a root"),
        "and its root"
    );
    edet_state::invariants::audit(&read).expect("the converted state passes the audit");
}

/// **A snapshot of protocols 17 to 19 converts to the state it held, no
/// window open**: the same season, a window open on a seated row, written as
/// a protocol-19 build would have written it (no seat carries a window),
/// reads back through `shape::read` with every seat's `stood` `None` and
/// everything else as it stood, byte for byte and root for root, and passes
/// the audit.
///
/// Mutation that bites: `shape::read` decoding 17 with this build's types
/// (the bytes do not decode), or `s17::Seat::into_next` opening a window
/// (the state differs).
#[test]
fn a_protocol_17_snapshot_converts_with_no_window_open() {
    let (state, seats, windows) = a_season_with_a_window();
    assert!(windows > 0, "the season holds a window to drop");
    let held = without_counts(&without_windows(&state));
    let written = encode(&s17::State::from(&state)).expect("the protocol-19 bytes");
    assert_eq!(
        written.len() + seats + 24 * windows + count_bytes(&state),
        encode(&state).expect("the bytes").len(),
        "17 lacks every seat's window, every member's count, the pass life and the cover window"
    );
    let read = shape::read(17, &written).expect("protocol 17 converts");
    assert!(
        read.members.values().all(|m| m.seat.as_ref().is_none_or(|s| s.stood.is_none())),
        "no row has its first purchase stood behind"
    );
    assert_eq!(read.members.values().filter(|m| m.seat.is_some()).count(), seats, "every seat kept");
    assert_eq!(encode(&read).expect("re-encoded"), encode(&held).expect("the bytes"), "the state it held");
    assert_eq!(
        edet_state::root::state_root(&read).expect("a root"),
        edet_state::root::state_root(&held).expect("a root"),
        "and its root"
    );
    edet_state::invariants::audit(&read).expect("the converted state passes the audit");
}

/// **A snapshot of protocols 20 to 24 converts to the state it held, every
/// count empty**: the same season, a member's count recorded, a
/// suspension's epoch kept, an exit pending, a row found empty, a last
/// rotation kept and the pass life and the cover window moved, written as a
/// protocol-24 build would have written it (no member carries any of the
/// five, and no pass life or cover window is kept), reads back through
/// `shape::read` with every count empty, no epoch of suspension, no exit
/// pending, no row found empty, no last rotation and the pass life and the
/// cover window at genesis, everything else as it stood, byte for byte and
/// root for root, and passes the audit.
///
/// Mutation that bites: `shape::read` decoding 20 with this build's types
/// (the bytes do not decode), `s20::Member::into_next` keeping an epoch of
/// suspension, or `s20::Params::into_next` writing another pass life or
/// cover window (the state differs).
#[test]
fn a_protocol_20_snapshot_converts_with_every_count_empty() {
    let mut state = a_season();
    // A count to drop: the season's purchases were made with a node
    // answering, which records none, so one stretch is written as an offline
    // purchase under a pass read today would record it.
    let epoch = state.epoch;
    let buyer = state
        .members
        .values_mut()
        .find(|m| m.status == edet_state::types::MemberStatus::Active && m.corridor.is_none())
        .expect("an active member");
    let top = buyer.count.top();
    buyer
        .count
        .stretches
        .insert(top, edet_state::types::Recorded { hi: top + 1_000, pass_epoch: epoch });
    // A suspension's epoch to drop, whatever the season voted.
    let row = state
        .members
        .values_mut()
        .find(|m| m.status == edet_state::types::MemberStatus::Active && m.corridor.is_none())
        .expect("an active member");
    row.status = edet_state::types::MemberStatus::Suspended;
    row.suspended_at = Some(state.epoch);
    row.exit_at = Some(state.epoch);
    row.empty_since = Some(state.epoch);
    row.last_rotation = Some(edet_state::types::LastRotation { opened_epoch: state.epoch, retired: Vec::new() });
    let target = row.id;
    state.validators.remove(&target);
    state.params.pass_life = 5.0;
    state.params.cover_window = 9.0;
    let held = without_counts(&state);
    let written = encode(&s20::State::from(&state)).expect("the protocol-24 bytes");
    assert_eq!(
        written.len() + count_bytes(&state),
        encode(&state).expect("the bytes").len(),
        "20 lacks every member's count, epoch of suspension, pending exit, epoch found empty and last rotation, and \
         the pass life and the cover window"
    );
    let read = shape::read(20, &written).expect("protocol 20 converts");
    assert!(
        read.members.values().all(|m| m.count == Default::default()
            && m.suspended_at.is_none()
            && m.exit_at.is_none()
            && m.empty_since.is_none()
            && m.last_rotation.is_none()),
        "no member has a count recorded, an epoch of suspension kept, an exit pending, an epoch found empty or a last \
         rotation"
    );
    assert_eq!(read.params.pass_life_epochs(), edet_kernel::constants::PASS_LIFE_EPOCHS, "the pass life at genesis");
    assert_eq!(
        read.params.cover_window_epochs(),
        edet_kernel::constants::COVER_WINDOW_EPOCHS,
        "the cover window at genesis"
    );
    assert_eq!(read.members[&target].status, edet_state::types::MemberStatus::Suspended, "the suspension kept");
    assert_eq!(encode(&read).expect("re-encoded"), encode(&held).expect("the bytes"), "the state it held");
    assert_eq!(
        edet_state::root::state_root(&read).expect("a root"),
        edet_state::root::state_root(&held).expect("a root"),
        "and its root"
    );
    edet_state::invariants::audit(&read).expect("the converted state passes the audit");
}

/// **A state naming an id space no ledger could have issued is refused by the
/// audit before anything is built.** The flows the audit builds are sized by
/// `next_member` (`State::flow_n`), and retiring a row leaves no trace of its
/// id, so nothing else holds `next_member` to the members a state carries: a
/// snapshot written by hand with one near `2^60` was audited by an allocation
/// of that size and panicked (`capacity overflow`), and one near `2^40` asked
/// for a terabyte. Past `State::MAX_MEMBER_IDS` it is a `Violation`, the
/// fail-stop's own refusal, named; at the ceiling the clause passes; and a
/// member holding an id the ledger never issued is refused the same way.
/// `fuzz/regressions/state_decode/` keeps the reproducer.
///
/// Mutation that bites: drop `id_space_holds` from the top of `audit_inner`
/// (the audit panics at `2^60`).
#[test]
fn an_id_space_past_any_a_ledger_issues_is_refused_before_the_audit_builds() {
    use edet_state::invariants::{audit, id_space_holds};
    let mut st = edet_state::state::State::default();
    for i in 0..3u8 {
        st.new_account(vec![[i + 1; 32]]);
    }
    for absurd in [0xff00_0000_0000_000a_u64, 1 << 40, edet_state::state::State::MAX_MEMBER_IDS + 1] {
        let mut crafted = st.clone();
        crafted.next_member = absurd;
        let refused = audit(&crafted).expect_err("an id space past the ceiling is refused");
        assert!(refused.0.contains("id space"), "named: {}", refused.0);
    }
    let mut at = st.clone();
    at.next_member = edet_state::state::State::MAX_MEMBER_IDS;
    assert!(id_space_holds(&at).is_ok(), "the ceiling itself is an id space a ledger may have");
    let mut short = st.clone();
    short.next_member = 2;
    assert!(id_space_holds(&short).is_err(), "member 2 holds an id the ledger has not issued");
    assert!(audit(&st).is_ok(), "and the ledger it was crafted from audits clean");
}
