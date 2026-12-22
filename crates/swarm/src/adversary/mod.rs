//! **The adversarial generator of the commit path**: every `Tx` variant with
//! each field drawn from a weighted mix of sane, boundary and malformed values,
//! applied through the one [`Driver`] to a founded, trading community, between
//! the acts that build each path's precondition (days, terms, halts, rewound
//! clocks, the end of time, ceremonies, rings, panels, a member writing past its
//! bond) and the recourse shapes, with the two trace invariants that read two
//! states where the audit reads one (`Fuzz::trace`, `Fuzz::trace_lent`).
//!
//! **One generator, two entropy sources.** `Fuzz<E>` makes every choice through
//! [`Entropy`]. `crates/state/tests/fuzz.rs` runs it over [`Rng`], a stream
//! seeded from an index, so a failing run is a pure function of its seed;
//! `fuzz/src/structured.rs` runs it over a fuzzer's bytes, so coverage guides
//! the same hand-weighted mix. What a run claims is the same from either: no
//! input panics the commit path, the audit is `Ok` after every step, and the
//! traces hold. A claim made of one source and not the other would be two
//! generators.
//!
//! The recourse shapes draw from a stream of their own (`Fuzz::shapes`), so the
//! alphabet's draw is the same whether or not a shape fires on a step. The
//! caller supplies that stream beside the first, of the same kind.

use std::collections::{BTreeMap, BTreeSet};

use edet_kernel::constants as k;
use edet_state::errors::Res;
use edet_state::shared::Shared;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

use crate::driver::Driver;
use crate::keys::{consensus_key, consensus_proof, fresh_key, member_key as key};
use crate::rng::{mix, Entropy, Rng};

/// What a founding seed member declares, in denomination units.
const SEED: f64 = 2500.0;
/// A maturity comfortably inside every horizon bound.
const MATURITY: u64 = 30;
/// What every seed index is mixed with, so index `i` names one run everywhere.
const BASE: u64 = 0xEDE7_F022;

/// Every variant, so the tally prints one line for each even when a run drew
/// none of it.
pub const VARIANTS: [&str; 24] = [
    "RegisterGuardians",
    "RotateRequest",
    "RotateVeto",
    "RotateFinalize",
    "SetConsensusKey",
    "Exit",
    "ListBeneficiaries",
    "Sale",
    "DeclareSeed",
    "Extend",
    "MarkExpired",
    "ArbAttest",
    "Propose",
    "Assent",
    "ForfeitBonds",
    "Withdraw",
    "CorridorSend",
    "CorridorMirror",
    "CorridorRefuse",
    "CorridorSettle",
    "CorridorSetUpdate",
    "CorridorPartnerUnit",
    "CorridorForward",
    "Stay",
];

/// The name of `tx`'s variant, one of [`VARIANTS`].
pub fn variant(tx: &Tx) -> &'static str {
    // Exhaustive, so a seventeenth variant does not compile until the
    // generator below is taught to draw it.
    match tx {
        Tx::RegisterGuardians { .. } => VARIANTS[0],
        Tx::RotateRequest { .. } => VARIANTS[1],
        Tx::RotateVeto { .. } => VARIANTS[2],
        Tx::RotateFinalize { .. } => VARIANTS[3],
        Tx::SetConsensusKey { .. } => VARIANTS[4],
        Tx::Exit { .. } => VARIANTS[5],
        Tx::ListBeneficiaries { .. } => VARIANTS[6],
        Tx::Sale { .. } => VARIANTS[7],
        Tx::DeclareSeed { .. } => VARIANTS[8],
        Tx::Extend { .. } => VARIANTS[9],
        Tx::MarkExpired { .. } => VARIANTS[10],
        Tx::ArbAttest { .. } => VARIANTS[11],
        Tx::Propose { .. } => VARIANTS[12],
        Tx::Assent { .. } => VARIANTS[13],
        Tx::ForfeitBonds { .. } => VARIANTS[14],
        Tx::Withdraw { .. } => VARIANTS[15],
        // The generator draws no partner: a corridor needs a chain's evidence,
        // which `tests/corridor.rs` builds.
        Tx::CorridorSend { .. } => VARIANTS[16],
        Tx::CorridorMirror { .. } => VARIANTS[17],
        Tx::CorridorRefuse { .. } => VARIANTS[18],
        Tx::CorridorSettle { .. } => VARIANTS[19],
        Tx::CorridorSetUpdate { .. } => VARIANTS[20],
        Tx::CorridorPartnerUnit { .. } => VARIANTS[21],
        Tx::CorridorForward { .. } => VARIANTS[22],
        Tx::Stay { .. } => VARIANTS[23],
    }
}

/// What a run did, by variant: how many were accepted, and every refusal by its
/// code. Printed, never asserted on — it is how a reader tells a fuzz that
/// reached dispatch from one the gate refused wholesale.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    by_variant: BTreeMap<&'static str, (u64, BTreeMap<&'static str, u64>)>,
    /// Distinct rows each crank path and each state reached, summed over seeds.
    reached: BTreeMap<&'static str, u64>,
    pub redenominations: u64,
    pub max_epoch: u64,
}

impl Tally {
    fn record(&mut self, name: &'static str, out: &Res<()>) {
        let row = self.by_variant.entry(name).or_default();
        match out {
            Ok(()) => row.0 += 1,
            Err(e) => *row.1.entry(e.0).or_default() += 1,
        }
    }

    /// Transactions accepted, over every variant.
    pub fn accepted(&self) -> u64 {
        self.by_variant.values().map(|row| row.0).sum()
    }

    /// Transactions refused by a named code, over every variant.
    pub fn refused(&self) -> u64 {
        self.by_variant.values().flat_map(|row| row.1.values()).sum()
    }

    /// How many distinct rows reached `fact` (`"defaulted"`, `"leg pair"`, ...),
    /// summed over the runs this tally holds.
    pub fn reached(&self, fact: &str) -> u64 {
        self.reached.get(fact).copied().unwrap_or(0)
    }

    /// How many distinct facts (`"defaulted"`, `"leg pair"`, ...) some row
    /// reached: how much of what the crank can write a run drove into.
    pub fn breadth(&self) -> usize {
        self.reached.values().filter(|&&rows| rows > 0).count()
    }

    pub fn print(&self) {
        for name in VARIANTS {
            let (ok, refused) = self.by_variant.get(name).cloned().unwrap_or_default();
            let total: u64 = refused.values().sum();
            println!("{name:>18}: {ok:>5} accepted, {total:>5} refused {refused:?}");
        }
        println!("re-denominations enacted: {}, furthest epoch: {}", self.redenominations, self.max_epoch);
        println!("reached: {:?}", self.reached);
    }
}

/// The rows a seed's run has driven into each state the crank and the
/// alphabet can write, by id, so a reader can see what a green run exercised.
#[derive(Default)]
struct Seen(BTreeMap<&'static str, BTreeSet<u64>>);

impl Seen {
    fn observe(&mut self, st: &State) {
        let mut mark = |fact: &'static str, id: u64| {
            self.0.entry(fact).or_default().insert(id);
        };
        for c in st.contracts.values() {
            if c.status == ContractStatus::Active && c.covered && c.covered_part() > 0 {
                mark("covered", c.id);
            }
            if c.status == ContractStatus::Active && c.uncovered > 0 {
                mark("iou", c.id);
            }
            match c.status {
                ContractStatus::Expired => mark("defaulted", c.id),
                ContractStatus::Cured => mark("cured", c.id),
                ContractStatus::Settled => mark("settled", c.id),
                ContractStatus::Active => {}
            }
            match c.owed {
                Owed::Community => mark("leg", c.id),
                Owed::Levy => mark("lent", c.id),
                _ => {}
            }
            if c.owed == Owed::Community && c.lent > 0 {
                mark("lent in part", c.id);
            }
            if c.owed == Owed::Levy && c.status == ContractStatus::Cured {
                mark("lent and paid back", c.id);
            }
            if c.arb_awarded && c.arb_award > 0 {
                mark("award", c.id);
            }
        }
        for m in st.members.values() {
            match m.status {
                MemberStatus::Suspended => mark("suspended", m.id),
                MemberStatus::Exited => mark("exited", m.id),
                MemberStatus::Active => {}
            }
            if m.pos > 0 {
                mark("negative debt", m.id);
            }
            if !m.beneficiaries.is_empty() {
                mark("listing", m.id);
            }
        }
        for id in st.forfeit_reserve.keys() {
            mark("forfeited", *id);
        }
        // The recourse shapes' scenes: a piece beside its leg, one that holds
        // nothing, and one whose holder owes its debtor back — a ring through
        // the piece.
        let live = |c: &&Shared<Contract>| {
            c.outstanding > 0 && matches!(c.status, ContractStatus::Active | ContractStatus::Expired)
        };
        for m in st.members.values() {
            for &(leg, piece) in &m.legs {
                let (Some(_), Some(p)) = (st.contracts.get(&leg).filter(live), st.contracts.get(&piece).filter(live))
                else {
                    continue;
                };
                mark("leg pair", piece);
                if !p.covered {
                    mark("piece holding nothing", piece);
                }
                if st
                    .contracts
                    .values()
                    .filter(live)
                    .any(|c| c.debtor == m.id && c.creditor == p.debtor)
                {
                    mark("ring through a piece", piece);
                }
            }
        }
    }

    fn close(self, st: &State, tally: &mut Tally) {
        for (fact, ids) in self.0 {
            *tally.reached.entry(fact).or_default() += ids.len() as u64;
        }
        let retired = (0..st.next_member).filter(|id| !st.members.contains_key(id)).count();
        let pruned = (0..st.next_contract).filter(|id| !st.contracts.contains_key(id)).count();
        *tally.reached.entry("retired").or_default() += retired as u64;
        *tally.reached.entry("pruned").or_default() += pruned as u64;
    }
}

/// A line of the run's account of itself, when it was asked for one.
macro_rules! note {
    ($f:expr, $($arg:tt)*) => {
        if $f.verbose {
            println!($($arg)*);
        }
    };
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Book an obligation: `creditor` lends to `debtor`.
fn lend(d: &mut Driver, creditor: MemberId, debtor: MemberId, amount: f64) -> ContractId {
    let id = d.st.next_contract;
    d.ok(
        Tx::Sale {
            seller: Party::Member(creditor),
            buyer: Party::Member(debtor),
            amount,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(creditor as usize), key(debtor as usize)],
    );
    id
}

/// The whole round trip that confers standing: `creditor` lends to `debtor`,
/// `debtor` honours it. A balance the debtor holds pays its purchase first, and
/// only a debt repaid stakes: so the purchase is `amount` on top of that
/// balance, and what the debtor then repays, and is staked for, is exactly
/// `amount`.
fn back(d: &mut Driver, creditor: MemberId, debtor: MemberId, amount: f64) {
    let held = State::from_minor(d.st.members[&debtor].pos);
    let contract = lend(d, creditor, debtor, amount + held);
    let c = d.st.contracts[&contract].clone();
    d.ok(Tx::repayment(c.debtor, c.creditor, amount), &[key(c.debtor as usize), key(c.creditor as usize)]);
}

/// The registration of `consensus_key(i)` for `member`, with the proof that
/// key's secret gives for this chain and the member's address.
fn set_key(st: &State, member: MemberId, i: usize) -> Tx {
    let address = st.members.get(&member).and_then(|m| m.address).unwrap_or_default();
    Tx::SetConsensusKey { member, key: Some(consensus_key(i)), proof: consensus_proof(i, &st.chain_id, &address) }
}

/// The community every run starts from: three founding seed members, the
/// first a validator, and six accounts that have traded. Standing earned by
/// round trips; a covered purchase and an IOU outstanding; negative debt on
/// the sellers; a listing; a guardian set with a rotation waiting out its
/// window; a panel; a consensus key on a member who holds no power; and an
/// open proposal. With the run-down and the levy on or off by `lapse`, and φ at
/// its genesis value: the defaults, which the state suites turn off to measure
/// one rule at a time, are part of what is fuzzed.
pub fn founded(lapse: bool) -> Driver {
    let mut st = State::default();
    for i in 0..3 {
        st.add_seed_member(vec![key(i)], SEED).expect("founding seed member");
    }
    for i in 3..9 {
        st.new_account(vec![key(i)]);
    }
    st.params.lapse = lapse;
    st.params.stake_fraction = k::STAKE_FRACTION;
    let mut c = Driver::new(st);
    c.st.set_consensus_key(0, consensus_key(0)).expect("consensus key");
    c.st.set_genesis_validator(0, 1).expect("genesis validator");
    for m in 3..9 {
        back(&mut c, m % 3, m, 800.0);
    }
    lend(&mut c, 0, 3, 300.0);
    lend(&mut c, 4, 5, 1_500.0);
    c.ok(Tx::ListBeneficiaries { supporter: 4, entries: vec![(6, 0.5), (7, 0.25)] }, &[key(4)]);
    c.ok(
        Tx::RegisterGuardians {
            member: 3,
            guardians: vec![4, 5],
            threshold: 2,
            veto_window_epochs: k::VETO_WINDOW_EPOCHS,
        },
        &[key(3)],
    );
    c.ok(
        Tx::RotateRequest { member: 3, new_keys: vec![fresh_key(usize::MAX, 0)] },
        &[key(4), key(5), fresh_key(usize::MAX, 0)],
    );
    c.ok(
        Tx::Sale {
            seller: Party::Member(6),
            buyer: Party::Member(7),
            amount: 400.0,
            maturity_epochs: MATURITY,
            arb: Some(ArbTermsWire { arbiters: [3, 4, 5].into(), quorum: 2, window_epochs: 20, award_cap: 500.0 }),
            offline: None,
        },
        &[key(6), key(7)],
    );
    let key_for_1 = set_key(&c.st, 1, 1);
    c.ok(key_for_1, &[key(1)]);
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 } }, &[key(0)]);
    // The sentence above, checked rather than believed: a fuzz started from a
    // fixture that lost one of these would pass for the wrong reason.
    let st = &c.st;
    let live = |r: &&Shared<Contract>| r.status == ContractStatus::Active;
    assert!(st.contracts.values().filter(live).any(|r| r.covered && r.covered_part() > 0), "a covered purchase");
    assert!(st.contracts.values().filter(live).any(|r| r.uncovered > 0), "an IOU");
    assert!(st.members.values().any(|m| m.pos > 0), "negative debt");
    assert!(!st.members[&4].beneficiaries.is_empty(), "a listing");
    assert!(st.members[&3].pending_rotation.is_some(), "a rotation waiting out its window");
    assert!(st.contracts.values().filter(live).any(|r| r.arb.is_some()), "a panel");
    assert!(st.members[&1].consensus_key.is_some() && !st.validators.contains_key(&1), "a key with no power");
    assert!(st.proposals.values().any(|p| !p.enacted), "an open proposal");
    c
}

/// One run: the chain, its two streams, and the draw's own state.
pub struct Fuzz<E: Entropy> {
    c: Driver,
    rng: E,
    index: u64,
    step: usize,
    /// Whether the run prints each envelope before it is applied and its
    /// outcome after, so the last lines of a red run name the transaction.
    verbose: bool,
    /// The chance each field of the transaction being drawn comes from the
    /// sane pool. Drawn per transaction, so a run holds near-valid traffic that
    /// keeps the economy moving beside traffic that is malformed throughout.
    sanity: f64,
    /// Keys minted for this run (`fresh_key(index, n)`).
    minted: u32,
    /// Envelopes already applied, for the replays.
    spent: Vec<([u8; 32], u64)>,
    /// The draw of the recourse shapes (`shape`), apart from `rng`, so a run
    /// draws the same alphabet whether or not a shape fires on a step.
    shapes: E,
    /// Every leg pair standing after the last write, with what its piece and
    /// its leg owed then (`trace`), and the unit they were owed in.
    pairs: Vec<Pair>,
    v_base: f64,
    /// Every leg owed back to the levy that still owes after the last write,
    /// with what it owes, and `recovered` and the epoch then (`trace`).
    lent: Lent,
}

/// What the second trace reads: what the levy lent of the legs that still
/// owe, what live rows owe exited creditors, what each member still here
/// holds, `recovered` and the epoch, after a write.
#[derive(Clone, Debug, Default)]
struct Lent {
    legs: BTreeMap<ContractId, u64>,
    /// What live rows still owe exited creditors: what their debtors pay on
    /// them goes to the reserve, or nets in kind with nothing moving.
    exited: BTreeMap<ContractId, u64>,
    /// What each member still here holds: a suspended holder's exit gives it
    /// up to the reserve (`apply::exit`).
    held: BTreeMap<MemberId, u64>,
    recovered: u64,
    epoch: u64,
}

/// A leg pair as `trace` reads it: its seed member, the leg, the piece, and
/// what each owed.
#[derive(Clone, Copy, Debug)]
struct Pair {
    holder: MemberId,
    leg: ContractId,
    piece: ContractId,
    leg_owed: u64,
    piece_owed: u64,
}

/// The chance a step runs a recourse shape instead of the alphabet.
const SHAPE_CHANCE: f64 = 0.015;

/// The two streams run `index` draws, the alphabet's and the shapes': one index
/// names one run everywhere.
pub fn streams(index: u64) -> (Rng, Rng) {
    (Rng::seeded(mix(BASE, index)), Rng::seeded(mix(BASE ^ 0x5EA5, index)))
}

impl Fuzz<Rng> {
    /// Run `index` over its own streams (`streams`).
    pub fn seeded(index: u64) -> Self {
        let (rng, shapes) = streams(index);
        Self::start(index, rng, shapes, founded)
    }
}

impl<E: Entropy> Fuzz<E> {
    /// A run named `index` over `rng` and `shapes`, from the community `scene`
    /// founds for the regime the first draw picks (`lapse`). The scene is a
    /// parameter so a caller that starts many runs founds each regime once and
    /// copies it; the run it gets is a fresh driver, audited after every write.
    pub fn start(index: u64, mut rng: E, shapes: E, scene: impl FnOnce(bool) -> Driver) -> Self {
        // One run in four founds with the run-down and the levy off, the
        // regime every other state suite measures in.
        let lapse = rng.below(4) != 0;
        let c = scene(lapse);
        let v_base = c.st.params.v_base;
        let mut f = Fuzz {
            c,
            rng,
            index,
            step: 0,
            verbose: false,
            sanity: 1.0,
            minted: 0,
            spent: Vec::new(),
            shapes,
            pairs: Vec::new(),
            v_base,
            lent: Lent::default(),
        };
        f.pairs = f.standing_pairs();
        f.lent = f.lent_now();
        f
    }

    /// Print each envelope before it is applied and its outcome after.
    pub fn verbose(mut self) -> Self {
        self.verbose = true;
        self
    }

    /// The two streams, once the run is over: what a recorder holds.
    pub fn into_streams(self) -> (E, E) {
        (self.rng, self.shapes)
    }

    /// **`steps` steps of the weighted mix**, every outcome on `tally`, the
    /// audit asked after each; fewer where the alphabet's stream runs out
    /// (`Entropy::spent`). Nothing is skipped: a panic anywhere, in the gate
    /// lockstep, in dispatch, in the crank or in the audit, fails the run where
    /// it happens, its envelope the last line printed.
    pub fn play(&mut self, steps: usize, tally: &mut Tally) {
        let mut seen = Seen::default();
        note!(self, "seed {}: founded, lapse {}", self.index, self.c.st.params.lapse);
        self.audit("at the founding");
        seen.observe(&self.c.st);
        for step in 0..steps {
            if self.rng.spent() {
                break;
            }
            self.step = step;
            let v_base = self.c.st.params.v_base;
            if self.shapes.chance(SHAPE_CHANCE) {
                self.shape(tally);
                if self.c.st.params.v_base != v_base {
                    tally.redenominations += 1;
                }
                seen.observe(&self.c.st);
                continue;
            }
            self.sanity = self.pick(&[0.95, 0.8, 0.5, 0.2]);
            match self.weighted(&[760, 130, 40, 30, 20, 15, 5]) {
                0 => {
                    let tx = self.tx();
                    let signers = self.signers(&tx);
                    let name = variant(&tx);
                    let out = self.submit(tx, signers);
                    tally.record(name, &out);
                }
                1 => self.advance(),
                2 => self.ceremony(tally),
                3 => self.renew(tally),
                4 => self.ring(tally),
                5 => self.dispute(tally),
                _ => self.siege(tally),
            }
            if self.c.st.params.v_base != v_base {
                tally.redenominations += 1;
            }
            seen.observe(&self.c.st);
        }
        tally.max_epoch = tally.max_epoch.max(self.c.st.epoch);
        note!(
            self,
            "seed {}: done at epoch {}, {} rows of {} issued, {} contracts",
            self.index,
            self.c.st.epoch,
            self.c.st.members.len(),
            self.c.st.next_member,
            self.c.st.contracts.len()
        );
        seen.close(&self.c.st, tally);
    }
}

mod alphabet;
mod draw;
mod shapes;
mod steps;
mod trace;
