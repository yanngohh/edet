//! The transaction alphabet of the generator: one constructor per `Tx` variant,
//! each field drawn from the weighted mix of sane, boundary and malformed
//! values.

use std::collections::BTreeSet;

use edet_kernel::constants as k;
use edet_state::params::Params;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

use edet_state::count::MAX_COUNT;

use crate::keys::{consensus_key, consensus_proof};
use crate::rng::Entropy;

use super::Fuzz;

impl<E: Entropy> Fuzz<E> {
    // ------------------------------------------------------- the alphabet --

    pub(super) fn tx(&mut self) -> Tx {
        match self.weighted(&[4, 4, 3, 3, 4, 3, 6, 30, 4, 4, 3, 5, 8, 8, 3, 4, 3]) {
            0 => self.register_guardians(),
            1 => self.rotate_request(),
            2 => Tx::RotateVeto { member: self.rotating() },
            3 => Tx::RotateFinalize { member: self.rotating() },
            4 => self.set_consensus_key(),
            5 => Tx::Exit { member: self.member() },
            6 => self.list_beneficiaries(),
            7 => self.sale(),
            8 => self.declare_seed(),
            9 => self.extend(),
            10 => Tx::MarkExpired { contract: self.contract() },
            11 => self.arb_attest(),
            12 => Tx::Propose { author: self.member(), kind: self.kind() },
            13 => self.assent(),
            14 => Tx::ForfeitBonds { member: self.member() },
            15 => self.withdraw(),
            _ => Tx::Stay { member: self.member() },
        }
    }

    fn register_guardians(&mut self) -> Tx {
        let member = self.member();
        let guardians: Vec<MemberId> = if self.sane() {
            let mut others: Vec<MemberId> = self.active().into_iter().filter(|&g| g != member).collect();
            self.shuffle(&mut others);
            others.truncate(2 + self.rng.below(2) as usize);
            others
        } else {
            match self.weighted(&[15, 15, 15, 15, 20, 10, 10]) {
                0 => Vec::new(),
                1 => vec![member],
                2 => vec![member, self.member()],
                3 => {
                    let g = self.member();
                    vec![g, g]
                }
                4 => (0..1 + self.rng.below(5)).map(|_| self.member()).collect(),
                5 => (0..17).map(|_| self.member()).collect(),
                _ => (0..100).map(|_| self.member()).collect(),
            }
        };
        let threshold = self.count(2, guardians.len() as u32);
        let veto_window_epochs = if self.sane() {
            k::VETO_WINDOW_EPOCHS + self.rng.below(31)
        } else {
            self.pick(&[
                0,
                1,
                k::VETO_WINDOW_EPOCHS - 1,
                k::VETO_WINDOW_EPOCHS,
                k::MAX_HORIZON_EPOCHS,
                k::MAX_HORIZON_EPOCHS + 1,
                u32::MAX as u64,
                u64::MAX,
            ])
        };
        Tx::RegisterGuardians { member, guardians, threshold, veto_window_epochs }
    }

    fn rotate_request(&mut self) -> Tx {
        let guarded = self.ids(|m| m.guardian.is_some() && m.pending_rotation.is_none());
        let member = if self.sane() { self.pick_or(&guarded, 3) } else { self.member() };
        let new_keys = if self.sane() {
            vec![self.mint()]
        } else {
            match self.weighted(&[12, 12, 12, 10, 12, 12, 10, 10, 10]) {
                0 => Vec::new(),
                1 => (0..8).map(|_| self.mint()).collect(),
                2 => (0..9).map(|_| self.mint()).collect(),
                3 => (0..100).map(|_| self.mint()).collect(),
                4 => {
                    let k = self.mint();
                    vec![k, k]
                }
                5 => {
                    let claimed = self.current_keys();
                    vec![self.pick_or(&claimed, [0; 32])]
                }
                6 => {
                    let pending = self.pending_keys();
                    let fresh = self.mint();
                    vec![fresh, self.pick_or(&pending, [0x5A; 32])]
                }
                7 => {
                    let consensus = self.consensus_keys();
                    vec![self.pick_or(&consensus, consensus_key(0))]
                }
                _ => (0..1 + self.rng.below(4)).map(|_| self.key()).collect(),
            }
        };
        Tx::RotateRequest { member, new_keys }
    }

    /// A member with a rotation parked when sane, any member otherwise.
    fn rotating(&mut self) -> MemberId {
        if self.sane() {
            let parked = self.ids(|m| m.pending_rotation.is_some());
            if !parked.is_empty() {
                return self.pick(&parked);
            }
        }
        self.member()
    }

    /// The proof for registering `key` for `member`, when the run holds its
    /// secret (`consensus_key(i)` for some index a member or a mint could
    /// name), and the proof of nothing otherwise.
    fn proof_of(&self, key: &Key, member: MemberId) -> [u8; 64] {
        let address = self.c.st.members.get(&member).and_then(|m| m.address).unwrap_or_default();
        let bound = self.c.st.next_member.min(1 << 32) as usize + 16;
        (0..bound)
            .find(|&i| consensus_key(i) == *key)
            .map(|i| consensus_proof(i, &self.c.st.chain_id, &address))
            .unwrap_or([0u8; 64])
    }

    /// A registration. A key the run holds the secret of (`consensus_key(i)`)
    /// carries its proof for the member it is registered for, so the claims
    /// are reached; any other key carries the proof of nothing, and is refused
    /// for it.
    fn set_consensus_key(&mut self) -> Tx {
        let member = self.member();
        let address = self.c.st.members.get(&member).and_then(|m| m.address).unwrap_or_default();
        let chain = self.c.st.chain_id.clone();
        let (key, proof) = if self.sane() {
            if self.rng.chance(0.2) {
                (None, [0u8; 64])
            } else {
                // A key no member, rotation or earlier mint of this run names.
                self.minted += 1;
                let i = (1 << 40) + (self.index as usize) * 65_536 + self.minted as usize;
                (Some(consensus_key(i)), consensus_proof(i, &chain, &address))
            }
        } else {
            let key = match self.weighted(&[15, 20, 15, 15, 15, 20]) {
                0 => None,
                1 => Some(self.key()),
                2 => Some(consensus_key(self.rng.below(self.c.st.next_member.min(1 << 32) + 1) as usize)),
                3 => Some(self.of(member)),
                4 => {
                    let pending = self.pending_keys();
                    Some(self.pick_or(&pending, [0x5A; 32]))
                }
                _ => {
                    let claimed = self.current_keys();
                    Some(self.pick_or(&claimed, [0; 32]))
                }
            };
            let proof = key.map_or([0u8; 64], |k| self.proof_of(&k, member));
            (key, proof)
        };
        Tx::SetConsensusKey { member, key, proof }
    }

    fn list_beneficiaries(&mut self) -> Tx {
        let supporter = self.member();
        let entries: Vec<(MemberId, f64)> = if self.sane() {
            let others: Vec<MemberId> = self.active().into_iter().filter(|&b| b != supporter).collect();
            (0..self.rng.below(4))
                .map(|_| (self.pick_or(&others, 0), (1 + self.rng.below(30)) as f64 / 100.0))
                .collect()
        } else {
            match self.weighted(&[10, 15, 15, 15, 15, 15, 15]) {
                0 => Vec::new(),
                1 => vec![(self.member(), 0.6), (self.member(), 0.6)],
                2 => vec![(self.member(), self.share())],
                3 => {
                    let b = self.member();
                    vec![(b, 0.3), (b, 0.3)]
                }
                4 => vec![(supporter, 0.5)],
                5 => (0..65).map(|_| (self.member(), 0.01)).collect(),
                _ => (0..1 + self.rng.below(6)).map(|_| (self.member(), self.share())).collect(),
            }
        };
        Tx::ListBeneficiaries { supporter, entries }
    }

    fn sale(&mut self) -> Tx {
        let (seller, buyer, amount, maturity_epochs) = match self.weighted(&[45, 20, 15, 10, 10]) {
            // A purchase between two members.
            0 => {
                let s = self.member();
                let b = self.other(s);
                (Party::Member(s), Party::Member(b), self.amount(), self.maturity())
            }
            // A repayment: a live row's debtor sells to its creditor, the
            // whole of what it owes them or a part.
            1 => {
                let owed: Vec<(MemberId, MemberId, u64)> = self
                    .c
                    .st
                    .contracts
                    .values()
                    .filter(|c| c.status == ContractStatus::Active && c.creditor_part() > 0)
                    .map(|c| (c.debtor, c.creditor, c.creditor_part()))
                    .collect();
                let (d, cr, part) = self.pick_or(&owed, (3, 0, 100));
                let amount = if self.sane() {
                    State::from_minor(if self.rng.chance(0.5) { part } else { (part / 2).max(1) })
                } else {
                    self.amount()
                };
                let maturity = if self.sane() { 0 } else { self.maturity() };
                (Party::Member(d), Party::Member(cr), amount, maturity)
            }
            // A newcomer's first trade.
            2 => {
                let s = self.member();
                let fresh = if self.sane() { self.mint() } else { self.key() };
                (Party::Member(s), Party::Key(fresh), self.amount(), self.maturity())
            }
            // A self-deal, under one name or two.
            3 => {
                let s = self.member();
                let other_name = if self.rng.chance(0.5) { Party::Member(s) } else { Party::Key(self.of(s)) };
                (Party::Member(s), other_name, self.amount(), self.maturity())
            }
            _ => (self.party(), self.party(), self.amount(), self.maturity()),
        };
        let arb = if self.rng.chance(0.15) {
            let parties: Vec<MemberId> = [seller, buyer]
                .iter()
                .filter_map(|p| match p {
                    Party::Member(id) => Some(*id),
                    Party::Key(k) => self.c.st.member_of_key(k),
                })
                .collect();
            Some(self.terms(&parties))
        } else {
            None
        };
        let offline = self.offline_terms(&buyer, amount);
        Tx::Sale { seller, buyer, amount, maturity_epochs, arb, offline }
    }

    /// **The offline terms a purchase carries**, one time in five; otherwise
    /// none, the purchase made with a node answering. When sane, a pass read
    /// inside its life and the stretch an honest single device signs: from
    /// the highest point of its buyer's count the ledger records, as far as
    /// the amount. Otherwise a pass read in the future, at genesis, at the end
    /// of time or too long ago for any window, and a stretch one another of
    /// the buyer's already claims, one below its floor, one that starts past
    /// its end, one longer than the purchase, one past the highest count, an
    /// empty one, or one past a gap, as a promise still in flight leaves.
    fn offline_terms(&mut self, buyer: &Party, amount: f64) -> Option<OfflineTerms> {
        if !self.rng.chance(0.2) {
            return None;
        }
        let st = &self.c.st;
        let count = match buyer {
            Party::Member(id) => st.members.get(id).map(|m| m.count.clone()),
            Party::Key(k) => st.member_of_key(k).and_then(|id| st.members.get(&id)).map(|m| m.count.clone()),
        }
        .unwrap_or_default();
        let (top, settled) = (edet_state::count::Figures::of(st, &count).top, count.settled);
        let len = if amount.is_finite() && amount > 0.0 { State::to_minor(amount) } else { 0 };
        let stretch = if self.sane() {
            Stretch { lo: top, hi: top.saturating_add(len) }
        } else {
            match self.weighted(&[20, 10, 10, 10, 10, 10, 10]) {
                0 => {
                    let lo = top.saturating_sub(self.rng.below(top.saturating_add(1)));
                    Stretch { lo, hi: lo.saturating_add(len) }
                }
                1 => {
                    let lo = settled.saturating_sub(1 + self.rng.below(100));
                    Stretch { lo, hi: lo.saturating_add(len) }
                }
                2 => Stretch { lo: top.saturating_add(len).saturating_add(1), hi: top },
                3 => Stretch { lo: top, hi: top.saturating_add(len).saturating_add(1 + self.rng.below(100)) },
                4 => {
                    let lo = MAX_COUNT.saturating_sub(len / 2);
                    Stretch { lo, hi: lo.saturating_add(len) }
                }
                5 => Stretch { lo: top, hi: top },
                _ => {
                    let lo = top.saturating_add(1 + self.rng.below(len.saturating_add(1)));
                    Stretch { lo, hi: lo.saturating_add(len) }
                }
            }
        };
        let epoch = self.c.st.epoch;
        let pass_epoch = if self.sane() {
            epoch.saturating_sub(self.rng.below(k::MAX_PASS_LIFE_EPOCHS + 1))
        } else {
            self.pick(&[epoch.saturating_add(1), 0, u64::MAX, epoch.saturating_sub(k::MAX_TX_LIFETIME_EPOCHS + 1)])
        };
        Some(OfflineTerms { pass_epoch, stretch })
    }

    /// Arbitration terms: three arbiters who are not parties, a quorum of two,
    /// a window inside the term and a sane ceiling when sane; otherwise no
    /// arbiters, seventeen, a party on the panel, unknown ids, quorums from
    /// zero to `u32::MAX`, windows from zero to `u64::MAX`, any ceiling.
    fn terms(&mut self, parties: &[MemberId]) -> ArbTermsWire {
        let arbiters: BTreeSet<MemberId> = if self.sane() {
            let mut pool: Vec<MemberId> = self.active().into_iter().filter(|a| !parties.contains(a)).collect();
            self.shuffle(&mut pool);
            pool.into_iter().take(3).collect()
        } else {
            match self.weighted(&[15, 15, 20, 25, 25]) {
                0 => Default::default(),
                1 => (0..=k::N_ARB as u64).collect(),
                2 => parties.iter().copied().chain([self.member()]).collect(),
                3 => (0..1 + self.rng.below(5)).map(|_| self.member()).collect(),
                _ => (0..k::N_ARB as u64).collect(),
            }
        };
        let len = arbiters.len() as u32;
        let quorum = self.count(len.clamp(1, 2), len);
        let window_epochs = if self.sane() {
            5 + self.rng.below(20)
        } else {
            self.pick(&[0, 1, k::MAX_HORIZON_EPOCHS, k::MAX_HORIZON_EPOCHS + 1, u32::MAX as u64, u64::MAX])
        };
        let award_cap = self.amount();
        ArbTermsWire { arbiters, quorum, window_epochs, award_cap }
    }

    fn declare_seed(&mut self) -> Tx {
        let seeds = self.seed_members();
        let member = if self.sane() { self.pick_or(&seeds, 0) } else { self.member() };
        let current = State::from_minor(self.c.st.seed_members.get(&member).copied().unwrap_or(0));
        let seed = if self.sane() {
            let lower = (current * self.rng.unit() * 100.0).floor() / 100.0;
            self.pick(&[current, lower, 0.0])
        } else if self.rng.chance(0.3) {
            self.pick(&[current + 0.01, current * 2.0, current - 0.001, current + f64::EPSILON])
        } else {
            self.amount()
        };
        Tx::DeclareSeed { member, seed }
    }

    fn extend(&mut self) -> Tx {
        let contract = self.contract();
        let epoch = self.c.st.epoch;
        let maturity = self.c.st.contracts.get(&contract).map_or(epoch, |c| c.maturity_epoch);
        let new_maturity_epoch = if self.sane() {
            maturity.saturating_add(1 + self.rng.below(60))
        } else {
            self.pick(&[
                0,
                maturity,
                maturity.saturating_sub(1),
                epoch.saturating_add(k::MAX_HORIZON_EPOCHS),
                epoch.saturating_add(k::MAX_HORIZON_EPOCHS + 1),
                u64::MAX - 1,
                u64::MAX,
            ])
        };
        Tx::Extend { contract, new_maturity_epoch }
    }

    fn arb_attest(&mut self) -> Tx {
        let panels: Vec<(ContractId, Vec<MemberId>, u64)> = self
            .c
            .st
            .contracts
            .values()
            .filter_map(|c| {
                c.arb
                    .as_ref()
                    .filter(|_| !c.arb_awarded)
                    .map(|a| (c.id, a.arbiters.iter().copied().collect(), a.amount))
            })
            .collect();
        let (row, panel, original) = if self.sane() && !panels.is_empty() {
            let i = self.rng.below(panels.len() as u64) as usize;
            panels[i].clone()
        } else {
            (self.contract(), Vec::new(), 0)
        };
        let arbiter = if self.sane() && !panel.is_empty() { self.pick(&panel) } else { self.member() };
        let amount =
            if self.sane() { State::from_minor(self.rng.below(original.saturating_add(1))) } else { self.amount() };
        Tx::ArbAttest { contract: row, arbiter, amount }
    }

    fn assent(&mut self) -> Tx {
        let proposal = self.proposal();
        let seeds = self.seed_members();
        let member = if self.sane() { self.pick_or(&seeds, 0) } else { self.member() };
        Tx::Assent { member, proposal }
    }

    fn withdraw(&mut self) -> Tx {
        let proposal = self.proposal();
        let author = match self.c.st.proposals.get(&proposal) {
            Some(p) if self.rng.chance(self.sanity) => p.author,
            _ => self.member(),
        };
        Tx::Withdraw { author, proposal }
    }

    /// Every `ProposalKind`, and every `ParamKey` for the one that names a
    /// dial.
    fn kind(&mut self) -> ProposalKind {
        match self.rng.below(6) {
            0 => {
                let key = self.param_key();
                ProposalKind::ParamChange { key, value: self.param_value(key) }
            }
            1 => {
                let (num, den) = if self.sane() {
                    self.in_band()
                } else {
                    let pool = [
                        0,
                        1,
                        2,
                        3,
                        1_000,
                        1_001,
                        16_487,
                        16_488,
                        10_000,
                        u32::MAX as u64,
                        1 << 53,
                        (1 << 53) + 1,
                        u64::MAX - 1,
                        u64::MAX,
                    ];
                    (self.pick(&pool), self.pick(&pool))
                };
                ProposalKind::Redenominate { num, den }
            }
            2 => ProposalKind::Suspend { member: self.member() },
            3 => ProposalKind::Unsuspend { member: self.member() },
            4 => {
                let member = self.member();
                let power = if self.sane() {
                    1 + self.rng.below(10)
                } else {
                    self.pick(&[0, 1, k::MAX_VALIDATOR_POWER, k::MAX_VALIDATOR_POWER + 1, u32::MAX as u64, u64::MAX])
                };
                ProposalKind::ValidatorPower { member, power }
            }
            _ => {
                let amount = if self.sane() { (1 + self.rng.below(100)) as f64 } else { self.amount() };
                ProposalKind::SeedAmendment { amount }
            }
        }
    }

    pub(super) fn param_key(&mut self) -> ParamKey {
        self.pick(&[
            ParamKey::RiskK,
            ParamKey::SealAmounts,
            ParamKey::BondFraction,
            ParamKey::StakeDecay,
            ParamKey::SeedRate,
            ParamKey::CoverHorizon,
            ParamKey::FadeTerms,
            ParamKey::SeatFraction,
            ParamKey::StakeFraction,
            ParamKey::PassLife,
            ParamKey::CoverWindow,
        ])
    }

    /// A value inside the dial's constitutional range when sane; otherwise its
    /// ends, just past each, and the values no range admits.
    pub(super) fn param_value(&mut self, key: ParamKey) -> f64 {
        let (lo, hi) = Params::safe_range(key);
        if self.sane() {
            return lo + (hi - lo) * self.rng.unit();
        }
        self.pick(&[
            lo,
            hi,
            lo.next_down(),
            hi.next_up(),
            (lo + hi) / 2.0,
            0.0,
            -0.0,
            -1.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            1e300,
            5e-324,
        ])
    }

    /// A re-denomination inside the band: both ways, at its edges, and the
    /// identity spelled with the largest integers there are.
    pub(super) fn in_band(&mut self) -> (u64, u64) {
        self.pick(&[
            (3, 2),
            (2, 3),
            (5, 4),
            (4, 5),
            (16_487, 10_000),
            (6_066, 10_000),
            (1, 1),
            (u64::MAX, u64::MAX),
            (u64::MAX - 1, u64::MAX),
        ])
    }
}
