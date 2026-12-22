//! **The transition function, under the audit, driven by coverage-guided
//! bytes**: a founded community, then up to `MAX_STEPS` steps, each a
//! transaction behind the screens a block's transactions pass, a corridor
//! partner's signed evidence, or the clock moving on.
//!
//! The deterministic fuzz in `crates/state/tests/fuzz.rs` draws from weighted
//! pools of sane, boundary and malformed values; this one lets the bytes choose
//! and lets coverage say which choices were new. Each transaction is the
//! derived `Arbitrary` shape of `Tx`, then folded onto the community's own ids,
//! keys and amounts in eight steps of nine (`Fold`), because an id
//! the ledger never issued is refused at the first lookup and a run of those
//! reaches nothing; the ninth is left as the bytes made it, which is what a
//! Byzantine proposer's block carries.
//!
//! # What reaches `apply` through a block
//!
//! A transaction is applied by the replica only after the screens a certified
//! block has passed that need no signature (`Replica::commit_block`):
//!
//! - `Block::decode`, and `shape_validity`: at most `MAX_TXS_PER_BLOCK`
//!   envelopes, each at most `MAX_SIGNERS_PER_TX` signers and as many
//!   signatures, **every `f64` in it a finite number** (`Tx::amounts_finite`),
//!   its encoding at most `MAX_TX_BYTES`, the block's at most `MAX_BLOCK_BYTES`
//!   and its signature work at most `MAX_SIGNATURES_PER_BLOCK`;
//! - `deterministic_validity`: the same, then `authorises` for each envelope
//!   (an envelope no required signer signed is not in a block);
//! - the signatures themselves (`verify_txs`), which the driver here stands in
//!   for by naming the signers: an empty signer set on a transition that is not
//!   a permissionless crank is refused, as `is_authenticated` refuses it.
//!
//! Each step here is a one-envelope block run through `deterministic_validity`
//! itself, so what it refuses is what the node refuses. An `f64` that is not
//! finite never reaches `apply`; one that is finite and off the grid does, as it
//! does in a block, and `apply` answers it.
//!
//! The ledger's id for the envelope (`SignedTx::id`) is the one `apply` is
//! handed, the clock is the block's, and the epoch crank, the gate memo, the
//! cached root and the cached audit run beside the definitions, held equal
//! (`Driver`).

use std::cell::RefCell;

use arbitrary::{Arbitrary, Unstructured};

use edet_kernel::constants as k;
use edet_node::block::{counter_nonce, deterministic_validity, is_permissionless, Block, SignedTx};
use edet_state::corridor::{
    mirrors_page_path, sends_page_path, MirrorRow, MirrorsPage, SendRow, SendsPage, WireMirrorStatus, WireSendStatus,
};
use edet_state::corridor::{UnitBody, UNIT_PATH, VALIDATORS_PATH};
use edet_state::errors::Res;
use edet_state::params::Params;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;
use edet_swarm::driver::Driver;
use edet_swarm::keys::{consensus_key, consensus_proof, fresh_key, member_key as key, stranger_key};

use crate::scene::{self, OURS, PEER};

/// The steps one input takes at most.
pub const MAX_STEPS: usize = 64;

/// What a founding seed member declares, in denomination units.
const SEED: f64 = 2500.0;
/// A maturity comfortably inside every horizon bound.
const MATURITY: u64 = 30;
/// How many members the community is founded with.
const MEMBERS: usize = 9;

// ------------------------------------------------------------ the scene --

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

/// The debtor of `contract` repays `amount` by selling it to the creditor.
fn repay(d: &mut Driver, contract: ContractId, amount: f64) {
    let c = d.st.contracts[&contract].clone();
    d.ok(Tx::repayment(c.debtor, c.creditor, amount), &[key(c.debtor as usize), key(c.creditor as usize)]);
}

/// The whole round trip that confers standing: lend, and be repaid.
fn back(d: &mut Driver, creditor: MemberId, debtor: MemberId, amount: f64) {
    let held = State::from_minor(d.st.members[&debtor].pos);
    let c = lend(d, creditor, debtor, amount + held);
    repay(d, c, amount);
}

/// The registration of `consensus_key(i)` for `member`, with the proof its
/// secret gives for this chain and the member's address.
fn set_key(st: &State, member: MemberId, i: usize) -> Tx {
    let address = st.members.get(&member).and_then(|m| m.address).unwrap_or_default();
    Tx::SetConsensusKey { member, key: Some(consensus_key(i)), proof: consensus_proof(i, &st.chain_id, &address) }
}

/// Propose `kind` as seed member 0 and take assents in order until it enacts.
fn vote(d: &mut Driver, kind: ProposalKind) {
    let pid = d.st.next_proposal;
    d.ok(Tx::Propose { author: 0, kind }, &[key(0)]);
    for member in 0..3u64 {
        if d.st.proposals[&pid].enacted {
            break;
        }
        d.ok(Tx::Assent { member, proposal: pid }, &[key(member as usize)]);
    }
    assert!(d.st.proposals[&pid].enacted, "three of three seed members carry a two-thirds act");
}

/// The community every run starts from: three founding seed members, the
/// first a validator, and six accounts that have traded, as
/// `crates/state/tests/fuzz.rs` founds one (standing earned by round trips; a
/// covered purchase and an IOU outstanding; negative debt on the sellers; a
/// listing; a guardian set with a rotation waiting out its window; a panel; a
/// consensus key on a member who holds no power; an open proposal), and a
/// corridor open to a partner whose keys the run holds.
fn founded(lapse: bool) -> Driver {
    let mut st = State::default();
    for i in 0..3 {
        st.add_seed_member(vec![key(i)], SEED).expect("founding seed member");
    }
    for i in 3..MEMBERS {
        st.new_account(vec![key(i)]);
    }
    st.params.lapse = lapse;
    st.params.stake_fraction = k::STAKE_FRACTION;
    st.set_consensus_key(0, consensus_key(0)).expect("consensus key");
    st.set_genesis_validator(0, 1).expect("genesis validator");
    let mut d = Driver::new(st);
    for m in 3..MEMBERS as u64 {
        back(&mut d, m % 3, m, 800.0);
    }
    lend(&mut d, 0, 3, 300.0);
    lend(&mut d, 4, 5, 1_500.0);
    d.ok(Tx::ListBeneficiaries { supporter: 4, entries: vec![(6, 0.5), (7, 0.25)] }, &[key(4)]);
    d.ok(
        Tx::RegisterGuardians {
            member: 3,
            guardians: vec![4, 5],
            threshold: 2,
            veto_window_epochs: k::VETO_WINDOW_EPOCHS,
        },
        &[key(3)],
    );
    d.ok(
        Tx::RotateRequest { member: 3, new_keys: vec![fresh_key(usize::MAX, 0)] },
        &[key(4), key(5), fresh_key(usize::MAX, 0)],
    );
    d.ok(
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
    let key_for_1 = set_key(&d.st, 1, 1);
    d.ok(key_for_1, &[key(1)]);
    d.ok(Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 } }, &[key(0)]);
    vote(
        &mut d,
        ProposalKind::OpenCorridor {
            partner_chain_id: PEER.into(),
            partner_set: scene::partner().set(),
            partner_height: 10,
            partner_unit: 100_000,
            forwarding: false,
        },
    );
    // The sentence above, checked rather than believed: a fuzz started from a
    // scene that lost one of these would pass for the wrong reason.
    let st = &d.st;
    let live = |r: &&edet_state::shared::Shared<Contract>| r.status == ContractStatus::Active;
    assert!(st.contracts.values().filter(live).any(|r| r.covered && r.covered_part() > 0), "a covered purchase");
    assert!(st.contracts.values().filter(live).any(|r| r.uncovered > 0), "an IOU");
    assert!(st.members.values().any(|m| m.pos > 0), "negative debt");
    assert!(!st.members[&4].beneficiaries.is_empty(), "a listing");
    assert!(st.members[&3].pending_rotation.is_some(), "a rotation waiting out its window");
    assert!(st.contracts.values().filter(live).any(|r| r.arb.is_some()), "a panel");
    assert!(st.members[&1].consensus_key.is_some() && !st.validators.contains_key(&1), "a key with no power");
    assert!(st.proposals.values().any(|p| !p.enacted), "an open proposal");
    assert!(st.corridors.get(PEER).is_some_and(|c| c.status == CorridorStatus::Open), "an open corridor");
    d
}

thread_local! {
    /// The scene, founded once a thread for each regime of the run-down and the
    /// levy, and copied to start a run.
    static SCENES: RefCell<[Option<Driver>; 2]> = const { RefCell::new([None, None]) };
}

/// A fresh run of the scene, audited after every transition and handing a
/// violation back rather than stopping the process on it.
fn scene(lapse: bool) -> Driver {
    SCENES.with(|cell| {
        let mut scenes = cell.borrow_mut();
        let slot = &mut scenes[usize::from(lapse)];
        slot.get_or_insert_with(|| founded(lapse))
            .clone_for_control()
            .report_violations()
    })
}

/// The state the runs start from, for the seeds a state decoder reads.
pub fn founded_state(lapse: bool) -> State {
    founded(lapse).st
}

/// The keys a step may name as signers: the community's own, the key a
/// rotation is parking, and two strangers'.
pub fn signer_keys() -> Vec<Key> {
    (0..MEMBERS)
        .map(key)
        .chain([fresh_key(usize::MAX, 0), stranger_key(0), stranger_key(1)])
        .collect()
}

// ----------------------------------------------------------------- steps --

/// One step of a run: seven in ten a transaction, two a crank, one the clock.
#[derive(Debug)]
pub enum Step {
    /// A transaction and who signs it.
    Tx(TxStep),
    /// The chain runs on: this many epochs, a day each, a block every day.
    Advance(u8),
    /// A corridor crank on evidence the partner's keys signed.
    Crank(Crank),
}

impl<'a> Arbitrary<'a> for Step {
    fn arbitrary(u: &mut Unstructured<'a>) -> arbitrary::Result<Step> {
        Ok(match u.int_in_range(0..=9)? {
            0..=6 => Step::Tx(u.arbitrary()?),
            7 | 8 => Step::Crank(u.arbitrary()?),
            _ => Step::Advance(u.arbitrary()?),
        })
    }
}

/// A transaction with the envelope around it.
#[derive(Debug)]
pub struct TxStep {
    pub tx: Tx,
    /// How the draw is folded onto the community: not at all one time in
    /// nine.
    pub fold: u8,
    /// Whether the signers are the ones the transition asks for: seven times
    /// in eight.
    pub natural: u8,
    /// Keys of `signer_keys` that sign besides: a bit each, thinned to about one
    /// in eight.
    pub signers: u16,
    /// Which of the natural signers is left out, one time in sixteen.
    pub left_out: u8,
    /// Reverse the order; sign twice.
    pub shuffle: u8,
    /// The window: expired once in sixteen, inside it most of the time, at the
    /// ceiling and past it.
    pub ttl: u8,
    /// Reuse the last nonce once in sixteen, so the id is one already spent.
    pub replay: u8,
}

/// Whether `tx` is one of the six that carry a partner's evidence, which a bare
/// draw of `Tx` cannot sign: the cranks (`Crank`) are how they are reached.
fn carries_evidence(tx: &Tx) -> bool {
    matches!(
        tx,
        Tx::CorridorMirror { .. }
            | Tx::CorridorRefuse { .. }
            | Tx::CorridorSettle { .. }
            | Tx::CorridorSetUpdate { .. }
            | Tx::CorridorPartnerUnit { .. }
            | Tx::CorridorForward { .. }
    )
}

impl<'a> Arbitrary<'a> for TxStep {
    /// The trade is the transition the ledger is for, so three draws in eight are
    /// a `Sale`; the rest are the alphabet's, drawn again (twice at most) where
    /// one carries evidence the draw cannot have signed.
    fn arbitrary(u: &mut Unstructured<'a>) -> arbitrary::Result<TxStep> {
        let tx = if u.int_in_range(0..=7)? < 3 {
            // A purchase made with no node answering one time in eight.
            Tx::Sale {
                seller: u.arbitrary()?,
                buyer: u.arbitrary()?,
                amount: u.arbitrary()?,
                maturity_epochs: u.arbitrary()?,
                arb: u.arbitrary()?,
                offline: if u.ratio(1, 8)? { Some(u.arbitrary()?) } else { None },
            }
        } else {
            let mut tx: Tx = u.arbitrary()?;
            for _ in 0..2 {
                if carries_evidence(&tx) {
                    tx = u.arbitrary()?;
                }
            }
            tx
        };
        Ok(TxStep {
            tx,
            fold: u.arbitrary()?,
            natural: u.arbitrary()?,
            signers: u.arbitrary()?,
            left_out: u.arbitrary()?,
            shuffle: u.arbitrary()?,
            ttl: u.arbitrary()?,
            replay: u.arbitrary()?,
        })
    }
}

/// A corridor crank: a transition nobody signs but the beneficiary of a mirror,
/// carrying a page of the partner's line and the attestations of its
/// validators.
#[derive(Arbitrary, Debug)]
pub struct Crank {
    /// Mirror, refuse, settle, set update, unit update, forward.
    pub kind: u8,
    pub n: u8,
    pub seller: Party,
    pub maturity: u64,
    pub rate: u64,
    pub page: Page,
    /// Which of the partner's keys attest, a bit each, and at what height past
    /// the base.
    pub who: u8,
    pub heights: [u8; 3],
    pub base: u8,
    pub nonce: [u8; 16],
    /// Bit 0: the path is not the one asked; 1: a signature is bad; 2: the body
    /// is the raw bytes; 3: a stranger attests too.
    pub flaws: u8,
    pub raw: Vec<u8>,
    pub signers: u16,
}

/// What a partner's page says.
#[derive(Arbitrary, Debug)]
pub struct Page {
    pub from: u8,
    pub limit: u8,
    pub next: u8,
    pub rows: Vec<Row>,
    pub other_stamp: bool,
    pub other_chain: bool,
    /// The set a validators page names: `(key, power)`.
    pub set: Vec<(u8, u8)>,
    pub unit: u64,
}

/// One send on a page.
#[derive(Arbitrary, Debug)]
pub struct Row {
    pub n: u8,
    pub beneficiary: u8,
    pub amount: u32,
    pub day: u8,
    pub status: u8,
    pub route: Vec<u8>,
}

// ------------------------------------------------------------------ fold --

/// Folds a drawn transaction onto the community it is applied to.
struct Fold<'a> {
    st: &'a State,
    keys: &'a [Key],
}

impl Fold<'_> {
    fn member(&self, x: MemberId) -> MemberId {
        x % (self.st.next_member + 1)
    }

    fn contract(&self, x: ContractId) -> ContractId {
        x % (self.st.next_contract + 2)
    }

    fn proposal(&self, x: ProposalId) -> ProposalId {
        x % (self.st.next_proposal + 2)
    }

    /// A key of the community's, its consensus keys', a stranger's or the
    /// bytes as drawn.
    fn key(&self, x: Key) -> Key {
        match x[0] % 8 {
            0 => x,
            1 => [0u8; 32],
            2 => consensus_key(usize::from(x[1]) % MEMBERS),
            _ => self.keys[usize::from(x[1]) % self.keys.len()],
        }
    }

    /// An offline purchase's terms: three times in four a pass read this
    /// epoch or up to seven before it, and the stretch an honest single
    /// device signs (from the highest point of its buyer's count the ledger
    /// records, as far as the amount); otherwise as drawn.
    fn offline(&self, buyer: &Party, amount: f64, offline: &mut Option<OfflineTerms>) {
        let Some(t) = offline else { return };
        if t.pass_epoch % 4 != 3 {
            t.pass_epoch = self.st.epoch.saturating_sub(t.pass_epoch % (k::MAX_PASS_LIFE_EPOCHS + 1));
        }
        if t.stretch.lo % 4 != 3 {
            let id = match buyer {
                Party::Member(id) => Some(*id),
                Party::Key(key) => self.st.member_of_key(key),
            };
            let top = id
                .and_then(|id| self.st.members.get(&id))
                .map_or(0, |m| edet_state::count::Figures::of(self.st, &m.count).top);
            let len = if amount.is_finite() && amount > 0.0 { State::to_minor(amount) } else { 0 };
            t.stretch = Stretch { lo: top, hi: top.saturating_add(len) };
        }
    }

    fn party(&self, p: &mut Party) {
        match p {
            Party::Member(id) => *id = self.member(*id),
            Party::Key(x) => *x = self.key(*x),
        }
    }

    /// A chain id: the partner, a stranger to the ledger, or as drawn.
    fn chain(&self, s: &mut String) {
        match s.len() % 4 {
            0 | 1 => *s = PEER.to_string(),
            2 => *s = "edet-other".to_string(),
            _ => {}
        }
    }

    /// An amount in major units: whole cents up to 2,000 five times in eight;
    /// otherwise a boundary of the grid, or the bits as drawn.
    fn amount(&self, x: f64) -> f64 {
        let bits = x.to_bits();
        let dust = self.st.params.dust;
        let ceiling = State::from_minor(k::MAX_AMOUNT_MINOR);
        match bits % 8 {
            0..=4 => ((bits >> 8) % 200_000 + 1) as f64 / 100.0,
            5 => {
                let pool = [
                    0.0,
                    -0.0,
                    dust,
                    dust / 2.0,
                    dust * 1.5,
                    0.001,
                    0.005,
                    1.0,
                    0.1 + 0.2,
                    ceiling,
                    ceiling - 0.01,
                    ceiling + 0.01,
                    ceiling * 2.0,
                    u32::MAX as f64,
                    u64::MAX as f64,
                    1e300,
                    -1.0,
                    -0.01,
                    f64::MAX,
                    5e-324,
                    f64::EPSILON,
                    f64::NAN,
                    f64::INFINITY,
                    f64::NEG_INFINITY,
                ];
                pool[((bits >> 8) as usize) % pool.len()]
            }
            _ => x,
        }
    }

    /// A listing's share: up to three tenths, otherwise a boundary.
    fn share(&self, x: f64) -> f64 {
        let bits = x.to_bits();
        match bits % 4 {
            0..=1 => ((bits >> 8) % 30 + 1) as f64 / 100.0,
            2 => {
                let pool = [0.0, 1.0, 1.0 + f64::EPSILON, 0.5, 0.999_999_999, -0.5, 1e300, 5e-324, f64::NAN];
                pool[((bits >> 8) as usize) % pool.len()]
            }
            _ => x,
        }
    }

    /// A term in epochs: inside the chain's term and cover horizon three times
    /// in four, otherwise a boundary of them.
    fn maturity(&self, x: u64) -> u64 {
        let p = &self.st.params;
        let (floor, cover) = (p.min_maturity_epochs, p.cover_horizon_epochs());
        match x % 4 {
            0..=2 => floor + (x >> 2) % (cover.saturating_sub(floor) + 1),
            _ => {
                let pool = [
                    0,
                    1,
                    floor.saturating_sub(1),
                    floor,
                    cover,
                    cover.saturating_add(1),
                    k::MAX_HORIZON_EPOCHS,
                    k::MAX_HORIZON_EPOCHS + 1,
                    u64::MAX,
                ];
                pool[((x >> 2) as usize) % pool.len()]
            }
        }
    }

    fn few(&self, x: u32, most: u32) -> u32 {
        x % (most + 1)
    }

    fn members(&self, ids: &mut Vec<MemberId>) {
        ids.truncate(8);
        ids.iter_mut().for_each(|id| *id = self.member(*id));
    }

    fn keys_of(&self, list: &mut Vec<Key>) {
        list.truncate(4);
        list.iter_mut().for_each(|x| *x = self.key(*x));
    }

    fn set(&self, set: &mut Vec<(Key, u64)>) {
        set.truncate(6);
        let partner = scene::partner();
        for (x, power) in set.iter_mut() {
            *x = match x[0] % 4 {
                0 => *x,
                _ => partner.public(usize::from(x[1]) % partner.keys.len()),
            };
            *power %= 6;
        }
    }

    fn terms(&self, t: &mut ArbTermsWire) {
        let mut arbiters: Vec<MemberId> = t.arbiters.iter().copied().take(5).collect();
        self.members(&mut arbiters);
        t.arbiters = arbiters.into_iter().collect();
        t.quorum = self.few(t.quorum, 5);
        t.window_epochs %= 60;
        t.award_cap = self.amount(t.award_cap);
    }

    fn kind(&self, kind: &mut ProposalKind) {
        match kind {
            ProposalKind::ParamChange { key, value } => {
                let (lo, hi) = Params::safe_range(*key);
                let bits = value.to_bits();
                *value = match bits % 8 {
                    0..=3 => lo + (hi - lo) * ((bits >> 8) % 10_001) as f64 / 10_000.0,
                    4 => lo,
                    5 => hi,
                    6 => [lo.next_down(), hi.next_up(), 0.0, -1.0, f64::NAN, 1e300][((bits >> 8) % 6) as usize],
                    _ => *value,
                };
            }
            ProposalKind::Redenominate { num, den } => {
                let pool =
                    [(3, 2), (2, 3), (5, 4), (4, 5), (16_487, 10_000), (6_066, 10_000), (1, 1), (u64::MAX, u64::MAX)];
                if !num.is_multiple_of(4) {
                    (*num, *den) = pool[(*den as usize) % pool.len()];
                }
            }
            ProposalKind::Suspend { member } | ProposalKind::Unsuspend { member } => *member = self.member(*member),
            ProposalKind::ValidatorPower { member, power } => {
                *member = self.member(*member);
                *power %= 12;
            }
            ProposalKind::SeedAmendment { amount } => *amount = self.amount(*amount),
            ProposalKind::OpenCorridor {
                partner_chain_id,
                partner_set,
                partner_height,
                partner_unit,
                forwarding: _,
            } => {
                self.chain(partner_chain_id);
                self.set(partner_set);
                *partner_height %= 40;
                *partner_unit %= 1_000_000;
            }
            ProposalKind::CloseCorridor { partner_chain_id } => self.chain(partner_chain_id),
            ProposalKind::RepointCorridor {
                partner_chain_id,
                new_chain_id,
                partner_set,
                partner_height,
                partner_unit,
                forwarding: _,
            } => {
                self.chain(partner_chain_id);
                self.chain(new_chain_id);
                self.set(partner_set);
                *partner_height %= 40;
                *partner_unit %= 1_000_000;
            }
            ProposalKind::CorridorRate { partner_chain_id, rate_ppb } => {
                self.chain(partner_chain_id);
                *rate_ppb = self.rate(*rate_ppb);
            }
            ProposalKind::CorridorForwards { partner_chain_id, forwarding: _ } => self.chain(partner_chain_id),
        }
    }

    /// A corridor rate: within a step of one to one three times in four.
    fn rate(&self, x: u64) -> u64 {
        match x % 4 {
            0..=2 => 500_000_000 + (x >> 2) % 1_500_000_000,
            _ => x,
        }
    }

    /// Fold `tx` onto the community, field by field: **every variant and every
    /// field is named**, so a new one does not compile until it is answered.
    fn tx(&self, tx: &mut Tx) {
        match tx {
            Tx::RegisterGuardians { member, guardians, threshold, veto_window_epochs } => {
                *member = self.member(*member);
                self.members(guardians);
                *threshold = self.few(*threshold, 4);
                *veto_window_epochs = if veto_window_epochs.is_multiple_of(2) {
                    k::VETO_WINDOW_EPOCHS
                } else {
                    *veto_window_epochs % 100
                };
            }
            Tx::RotateRequest { member, new_keys } => {
                *member = self.member(*member);
                self.keys_of(new_keys);
            }
            Tx::RotateVeto { member }
            | Tx::RotateFinalize { member }
            | Tx::Exit { member }
            | Tx::Stay { member }
            | Tx::ForfeitBonds { member } => *member = self.member(*member),
            Tx::SetConsensusKey { member, key, proof } => {
                *member = self.member(*member);
                if let Some(x) = key {
                    if !x[2].is_multiple_of(4) {
                        let i = usize::from(x[1]) % MEMBERS;
                        let address = self.st.members.get(member).and_then(|m| m.address).unwrap_or_default();
                        *x = consensus_key(i);
                        *proof = consensus_proof(i, &self.st.chain_id, &address);
                    } else {
                        // A key of the community's, whose proof the member cannot give.
                        *x = self.key(*x);
                    }
                }
            }
            Tx::ListBeneficiaries { supporter, entries } => {
                *supporter = self.member(*supporter);
                entries.truncate(4);
                for (id, share) in entries.iter_mut() {
                    *id = self.member(*id);
                    *share = self.share(*share);
                }
            }
            Tx::Sale { seller, buyer, amount, maturity_epochs, arb, offline } => {
                self.party(seller);
                self.party(buyer);
                *amount = self.amount(*amount);
                *maturity_epochs = self.maturity(*maturity_epochs);
                if let Some(terms) = arb {
                    self.terms(terms);
                }
                self.offline(buyer, *amount, offline);
            }
            Tx::DeclareSeed { member, seed } => {
                *member = self.member(*member);
                *seed = self.amount(*seed);
            }
            Tx::Extend { contract, new_maturity_epoch } => {
                *contract = self.contract(*contract);
                *new_maturity_epoch %= self.st.epoch + 120;
            }
            Tx::MarkExpired { contract } => *contract = self.contract(*contract),
            Tx::ArbAttest { contract, arbiter, amount } => {
                *contract = self.contract(*contract);
                *arbiter = self.member(*arbiter);
                *amount = self.amount(*amount);
            }
            Tx::Propose { author, kind } => {
                *author = self.member(*author);
                self.kind(kind);
            }
            Tx::Assent { member, proposal } => {
                *member = self.member(*member);
                *proposal = self.proposal(*proposal);
            }
            Tx::Withdraw { author, proposal } => {
                *author = self.member(*author);
                *proposal = self.proposal(*proposal);
            }
            Tx::CorridorSend { sender, partner, beneficiary, amount, maturity_epochs, route } => {
                *sender = self.member(*sender);
                self.chain(partner);
                *beneficiary = self.key(*beneficiary);
                *amount = self.amount(*amount);
                *maturity_epochs = self.maturity(*maturity_epochs);
                route.truncate(4);
                route.iter_mut().for_each(|c| self.chain(c));
            }
            Tx::CorridorMirror { partner, n, evidence: _, seller, maturity_epochs, rate_ppb } => {
                self.chain(partner);
                *n %= 8;
                self.party(seller);
                *maturity_epochs = self.maturity(*maturity_epochs);
                *rate_ppb = if rate_ppb.is_multiple_of(2) { 1_000_000_000 } else { self.rate(*rate_ppb) };
            }
            Tx::CorridorRefuse { partner, evidence: _ }
            | Tx::CorridorSettle { partner, evidence: _ }
            | Tx::CorridorSetUpdate { partner, evidence: _ }
            | Tx::CorridorPartnerUnit { partner, evidence: _ } => self.chain(partner),
            Tx::CorridorForward { partner, n, evidence: _ } => {
                self.chain(partner);
                *n %= 8;
            }
        }
    }

    /// The first key of a member, or one nobody holds for an id with no row.
    fn of(&self, id: MemberId) -> Key {
        self.st
            .members
            .get(&id)
            .and_then(|m| m.keys.first().copied())
            .unwrap_or([0xEE; 32])
    }

    /// The signers an honest client would gather for `tx`.
    fn natural(&self, tx: &Tx) -> Vec<Key> {
        let st = self.st;
        let party = |p: &Party| match p {
            Party::Member(id) => self.of(*id),
            Party::Key(x) => *x,
        };
        match tx {
            Tx::RegisterGuardians { member, .. }
            | Tx::RotateVeto { member }
            | Tx::SetConsensusKey { member, .. }
            | Tx::Exit { member }
            | Tx::DeclareSeed { member, .. }
            | Tx::Assent { member, .. }
            | Tx::Stay { member } => vec![self.of(*member)],
            // The guardians, and the keys it parks: the new device signs.
            Tx::RotateRequest { member, new_keys } => st
                .members
                .get(member)
                .and_then(|m| m.guardian.as_ref())
                .map(|g| {
                    g.guardians
                        .iter()
                        .map(|&g| self.of(g))
                        .chain(new_keys.iter().copied())
                        .collect()
                })
                .unwrap_or_default(),
            Tx::RotateFinalize { .. } | Tx::MarkExpired { .. } | Tx::ForfeitBonds { .. } => Vec::new(),
            Tx::ListBeneficiaries { supporter, .. } => vec![self.of(*supporter)],
            Tx::Sale { seller, buyer, .. } => vec![party(seller), party(buyer)],
            Tx::Extend { contract, .. } => st
                .contracts
                .get(contract)
                .map(|c| vec![self.of(c.debtor), self.of(c.creditor)])
                .unwrap_or_default(),
            Tx::ArbAttest { arbiter, .. } => vec![self.of(*arbiter)],
            Tx::Propose { author, .. } | Tx::Withdraw { author, .. } => vec![self.of(*author)],
            Tx::CorridorSend { sender, .. } => vec![self.of(*sender)],
            Tx::CorridorMirror { seller, .. } => vec![party(seller)],
            Tx::CorridorRefuse { .. }
            | Tx::CorridorSettle { .. }
            | Tx::CorridorSetUpdate { .. }
            | Tx::CorridorPartnerUnit { .. }
            | Tx::CorridorForward { .. } => Vec::new(),
        }
    }
}

// ----------------------------------------------------------------- cranks --

fn beneficiary_hex(keys: &[Key], who: u8) -> String {
    keys[usize::from(who) % keys.len()].iter().map(|b| format!("{b:02x}")).collect()
}

impl Crank {
    /// The transaction, and the signers it goes out with.
    fn build(&self, keys: &[Key]) -> (Tx, Vec<Key>) {
        let partner = scene::partner();
        let page = &self.page;
        // Three times in four the page is whole: of this stamp and served by the
        // partner, covering the number the crank is about, its first row that
        // number's, paid to the seller. The rest are as drawn.
        let whole = self.who >= 64;
        let other_stamp = page.other_stamp && !whole;
        let stamp =
            if other_stamp { edet_state::codec::PROTOCOL_VERSION + 1 } else { edet_state::codec::PROTOCOL_VERSION };
        let served_by = if page.other_chain && !whole { "edet-other" } else { PEER };
        let n = u64::from(self.n) % 8;
        let seller = match self.seller {
            Party::Member(id) => Party::Member(id % (MEMBERS as u64 + 1)),
            Party::Key(x) => Party::Key(keys[usize::from(x[1]) % keys.len()]),
        };
        let seller_at = match seller {
            Party::Member(id) => (id as usize).min(keys.len() - 1),
            Party::Key(x) => keys.iter().position(|k| *k == x).unwrap_or(0),
        };
        let (from, limit) = if whole {
            let from = n - u64::from(page.from) % (n + 1).min(3);
            (from, n - from + 1 + u64::from(page.limit) % 3)
        } else {
            (u64::from(page.from), u64::from(page.limit))
        };
        let row_n = |i: usize, r: &Row| if whole && i == 0 { n } else { u64::from(r.n) };
        let (path, body) = match self.kind % 6 {
            2 => (
                mirrors_page_path(OURS, from, limit),
                serde_json::to_vec(&MirrorsPage {
                    partner: OURS.into(),
                    chain_id: served_by.into(),
                    from,
                    next_mirror: u64::from(page.next),
                    rows: page
                        .rows
                        .iter()
                        .take(6)
                        .enumerate()
                        .map(|(i, r)| MirrorRow {
                            n: row_n(i, r),
                            status: match r.status % 3 {
                                0 => WireMirrorStatus::Pending,
                                1 => WireMirrorStatus::Mirrored,
                                _ => WireMirrorStatus::Refused,
                            },
                        })
                        .collect(),
                    protocol: stamp,
                }),
            ),
            3 => {
                let set: Vec<serde_json::Value> = page
                    .set
                    .iter()
                    .take(6)
                    .map(|&(who, power)| {
                        let x: String = if who.is_multiple_of(3) {
                            beneficiary_hex(keys, who)
                        } else {
                            partner
                                .public(usize::from(who) % partner.keys.len())
                                .iter()
                                .map(|b| format!("{b:02x}"))
                                .collect()
                        };
                        serde_json::json!({ "consensus_key": x, "power": u64::from(power) % 6 })
                    })
                    .collect();
                (
                    VALIDATORS_PATH.to_string(),
                    serde_json::to_vec(&serde_json::json!({ "chain_id": served_by, "validators": set })),
                )
            }
            4 => (
                UNIT_PATH.to_string(),
                serde_json::to_vec(&UnitBody { chain_id: served_by.into(), v_base_minor: page.unit % 2_000_000 }),
            ),
            _ => (
                sends_page_path(OURS, from, limit),
                serde_json::to_vec(&SendsPage {
                    partner: OURS.into(),
                    chain_id: served_by.into(),
                    from,
                    next_send: u64::from(page.next),
                    sends: page
                        .rows
                        .iter()
                        .take(6)
                        .enumerate()
                        .map(|(i, r)| SendRow {
                            n: row_n(i, r),
                            sender: 4,
                            beneficiary: beneficiary_hex(
                                keys,
                                if whole && i == 0 { seller_at as u8 } else { r.beneficiary },
                            ),
                            amount_minor: u64::from(r.amount) % 2_000_000,
                            day: u64::from(r.day),
                            status: match if whole && i == 0 { 0 } else { r.status % 5 } {
                                0..=1 => WireSendStatus::Sent,
                                2 => WireSendStatus::Mirrored,
                                3 => WireSendStatus::Refused,
                                _ => WireSendStatus::Lost,
                            },
                            route: r
                                .route
                                .iter()
                                .take(4)
                                .map(|c| ["edet-other", PEER, OURS, "edet-third"][usize::from(*c) % 4].to_string())
                                .collect(),
                            forwarded_from: None,
                        })
                        .collect(),
                    protocol: stamp,
                }),
            ),
        };
        // Three times in four the evidence is whole and the whole set attests;
        // the flaws and the partial sets are the fourth.
        let (flaws, who) = if whole { (0, 0b111) } else { (self.flaws, self.who) };
        let body = if flaws & 4 != 0 { self.raw.clone() } else { body.expect("a page writes") };
        let asked = path.clone();
        let path = if flaws & 1 != 0 { format!("{asked}&x") } else { asked };
        let mut attestations = Vec::new();
        for i in 0..partner.keys.len() {
            if who >> i & 1 == 1 {
                let height = 10 + u64::from(self.base) + u64::from(self.heights[i]);
                let digest = edet_state::attest::attest_digest(PEER, height, "GET", &path, &self.nonce, &body);
                let mut signature = partner.sign(i, &digest);
                if flaws & 2 != 0 && i == 0 {
                    signature[7] ^= 1;
                }
                attestations.push((partner.public(i), height, signature));
            }
        }
        if flaws & 8 != 0 {
            attestations.push((stranger_key(0), 12, [1u8; 64]));
        }
        let evidence = Evidence { path, body, nonce: self.nonce, attestations };
        let partner_name = PEER.to_string();
        let tx = match self.kind % 6 {
            0 => Tx::CorridorMirror {
                partner: partner_name,
                n,
                evidence,
                seller,
                maturity_epochs: MATURITY + self.maturity % 40,
                rate_ppb: if self.rate.is_multiple_of(4) { self.rate } else { 1_000_000_000 },
            },
            1 => Tx::CorridorRefuse { partner: partner_name, evidence },
            2 => Tx::CorridorSettle { partner: partner_name, evidence },
            3 => Tx::CorridorSetUpdate { partner: partner_name, evidence },
            4 => Tx::CorridorPartnerUnit { partner: partner_name, evidence },
            _ => Tx::CorridorForward { partner: partner_name, n, evidence },
        };
        let signers = match &tx {
            Tx::CorridorMirror { seller, .. } => match seller {
                Party::Member(id) if (*id as usize) < MEMBERS => vec![key(*id as usize)],
                Party::Member(_) => Vec::new(),
                Party::Key(x) => vec![*x],
            },
            _ => Vec::new(),
        };
        let mut signers = signers;
        for (i, x) in keys.iter().enumerate() {
            if self.signers >> i & 1 == 1 && !signers.contains(x) {
                signers.push(*x);
            }
        }
        (tx, signers)
    }
}

// ------------------------------------------------------------------- run --

/// Whether a run prints each step and its answer (`EDET_FUZZ_TRACE`), which is
/// how a crash is read.
fn tracing() -> bool {
    thread_local! { static ON: bool = std::env::var_os("EDET_FUZZ_TRACE").is_some(); }
    ON.with(|on| *on)
}

/// A step the node would not have put in a block, said when a run is traced.
fn skipped(why: &str) -> Option<Res<()>> {
    if tracing() {
        eprintln!("  not in a block: {why}");
    }
    None
}

/// What a run did, by what became of each step: the count the corpus gate reads
/// to say its inputs reach `apply` and not only the screens before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reach {
    /// Transactions `apply` accepted.
    pub accepted: u32,
    /// Transactions `apply` refused, by a named error.
    pub refused: u32,
    /// Transactions the block rules keep out of a block, so `apply` never saw them.
    pub screened: u32,
    /// Steps that moved the clock.
    pub advanced: u32,
}

impl std::ops::AddAssign for Reach {
    fn add_assign(&mut self, other: Reach) {
        self.accepted += other.accepted;
        self.refused += other.refused;
        self.screened += other.screened;
        self.advanced += other.advanced;
    }
}

/// One run: the scene, the keys, and the envelope counters.
struct Run {
    reach: Reach,
    d: Driver,
    keys: Vec<Key>,
    nonce: u64,
    height: u64,
}

impl Run {
    fn new(lapse: bool) -> Run {
        Run { reach: Reach::default(), d: scene(lapse), keys: signer_keys(), nonce: 0, height: 0 }
    }

    /// Put `tx` through the screens a block's transactions pass and, if it is
    /// in one, apply it. `None` where the node would not have it in a block.
    fn submit(&mut self, tx: Tx, signers: Vec<Key>, ttl: u8, replay: bool) -> Option<Res<()>> {
        if !replay {
            self.nonce += 1;
        }
        let epoch = self.d.st.epoch;
        let not_after = match ttl % 16 {
            0 => epoch.saturating_sub(1),
            n @ 1..=12 => epoch + 1 + u64::from(n % 5),
            13 => epoch + k::MAX_TX_LIFETIME_EPOCHS,
            _ => epoch + k::MAX_TX_LIFETIME_EPOCHS + 1,
        };
        let signatures = vec![vec![0u8; 64]; signers.len()];
        let stx = SignedTx { tx, nonce: counter_nonce(self.nonce), not_after_epoch: not_after, signers, signatures };
        // The signatures are the driver's to stand in for; the empty signer set
        // is the one thing about them a block's rules refuse without a curve.
        if stx.signers.is_empty() && !is_permissionless(&stx.tx) {
            return skipped("an unsigned envelope that is no crank");
        }
        self.height += 1;
        let block =
            Block { height: self.height, time_secs: self.d.st.last_begin_secs, app_hash: [0u8; 32], txs: vec![stx] };
        if let Err(why) = deterministic_validity(&block, &self.d.st) {
            return skipped(&why.to_string());
        }
        let stx = block.txs.into_iter().next()?;
        // The same non-finite check, asked of what is about to be applied: the
        // screen above is what keeps it out, and this is the claim.
        assert!(stx.tx.amounts_finite(), "a transaction carrying a non-finite amount passed the block rules");
        let id = stx.id(OURS).ok()?;
        Some(self.d.apply_raw(stx.tx, id, stx.not_after_epoch, &stx.signers))
    }

    fn step(&mut self, index: usize, step: Step) {
        let shown = tracing().then(|| format!("{step:?}"));
        let moves_the_clock = matches!(step, Step::Advance(_));
        let outcome = match step {
            Step::Advance(n) => {
                let n = u64::from(n % 4);
                if n > 0 {
                    self.d.goto(self.d.st.epoch + n);
                }
                None
            }
            Step::Tx(s) => self.tx_step(s),
            Step::Crank(c) => {
                let (tx, signers) = c.build(&self.keys);
                self.submit(tx, signers, 3, false)
            }
        };
        match &outcome {
            Some(Ok(())) => self.reach.accepted += 1,
            Some(Err(_)) => self.reach.refused += 1,
            None if moves_the_clock => self.reach.advanced += 1,
            None => self.reach.screened += 1,
        }
        if let Some(shown) = shown {
            eprintln!("step {index}: {shown}\n  -> {outcome:?}");
        }
        if let Some(v) = self.d.violation() {
            panic!("step {index}: {v}");
        }
    }

    fn tx_step(&mut self, s: TxStep) -> Option<Res<()>> {
        let TxStep { mut tx, fold, natural: honest, signers, left_out, shuffle, ttl, replay } = s;
        let mut natural = Vec::new();
        {
            let f = Fold { st: &self.d.st, keys: &self.keys };
            if fold % 9 != 8 {
                f.tx(&mut tx);
            }
            if !honest.is_multiple_of(8) {
                natural = f.natural(&tx);
                if !natural.is_empty() && left_out.is_multiple_of(16) {
                    natural.remove(usize::from(left_out / 16) % natural.len());
                }
            }
        }
        let mut list = natural;
        let extras = signers & (signers >> 3) & (signers >> 6);
        for (i, x) in self.keys.iter().enumerate() {
            if extras >> i & 1 == 1 {
                list.push(*x);
            }
        }
        if shuffle & 1 == 1 {
            list.reverse();
        }
        if shuffle & 2 == 2 {
            if let Some(&first) = list.first() {
                list.push(first);
            }
        }
        self.submit(tx, list, ttl, replay.is_multiple_of(16))
    }
}

/// **`apply` refuses or accepts; it never panics, and the audit stays green.**
/// Any violation, and any panic, is a crash; a refusal is not.
pub fn apply_sequence(data: &[u8]) {
    let _ = apply_sequence_reach(data);
}

/// `apply_sequence`, and what its steps came to.
pub fn apply_sequence_reach(data: &[u8]) -> Reach {
    let mut u = Unstructured::new(data);
    let Ok(lapse) = bool::arbitrary(&mut u) else { return Reach::default() };
    let Ok(count) = u.int_in_range(0..=MAX_STEPS) else { return Reach::default() };
    let mut run = Run::new(lapse);
    for index in 0..count {
        if u.is_empty() {
            break;
        }
        let Ok(step) = Step::arbitrary(&mut u) else { break };
        run.step(index, step);
    }
    run.reach
}
