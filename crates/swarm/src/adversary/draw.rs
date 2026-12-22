//! The draw and the pools of the generator: weighted choices through the
//! entropy source, and the members, contracts, proposals, amounts and keys they
//! pick from the current state.

use edet_kernel::constants as k;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

use crate::keys::{consensus_key, fresh_key, member_key as key, stranger_key};
use crate::rng::Entropy;

use super::Fuzz;

impl<E: Entropy> Fuzz<E> {
    // ------------------------------------------------------------ the draw --

    pub(super) fn weighted(&mut self, weights: &[u64]) -> usize {
        let mut r = self.rng.below(weights.iter().sum());
        for (i, &w) in weights.iter().enumerate() {
            if r < w {
                return i;
            }
            r -= w;
        }
        weights.len() - 1
    }

    pub(super) fn sane(&mut self) -> bool {
        self.rng.chance(self.sanity)
    }

    pub(super) fn pick<T: Copy>(&mut self, xs: &[T]) -> T {
        xs[self.rng.below(xs.len() as u64) as usize]
    }

    pub(super) fn pick_or<T: Copy>(&mut self, xs: &[T], or: T) -> T {
        if xs.is_empty() {
            or
        } else {
            self.pick(xs)
        }
    }

    pub(super) fn shuffle<T>(&mut self, xs: &mut [T]) {
        for i in (1..xs.len()).rev() {
            let j = self.rng.below(i as u64 + 1) as usize;
            xs.swap(i, j);
        }
    }

    // ---------------------------------------------------------- the pools --

    pub(super) fn ids(&self, f: impl Fn(&Member) -> bool) -> Vec<MemberId> {
        self.c.st.members.values().filter(|m| f(m)).map(|m| m.id).collect()
    }

    pub(super) fn active(&self) -> Vec<MemberId> {
        self.ids(|m| m.status == MemberStatus::Active)
    }

    pub(super) fn seed_members(&self) -> Vec<MemberId> {
        self.c.st.seed_members.keys().copied().collect()
    }

    /// A member id: an active member when the field is sane; otherwise any
    /// row (suspended and exited included), an id issued and since retired,
    /// the next id to be issued, ids past it, and the extremes.
    pub(super) fn member(&mut self) -> MemberId {
        let next = self.c.st.next_member;
        if self.sane() {
            let active = self.active();
            return self.pick_or(&active, 0);
        }
        match self.weighted(&[30, 15, 15, 10, 10, 8, 6, 6]) {
            0 => {
                let all = self.ids(|_| true);
                self.pick_or(&all, 0)
            }
            1 => {
                let out = self.ids(|m| m.status != MemberStatus::Active);
                self.pick_or(&out, next)
            }
            2 => self.rng.below(next.max(1)),
            3 => next,
            4 => next.saturating_add(1 + self.rng.below(1_000)),
            5 => u64::MAX,
            6 => u64::MAX - 1,
            _ => u32::MAX as u64,
        }
    }

    /// A member other than `not` when the field is sane, which is how a sane
    /// draw stays clear of a self-deal; any member otherwise.
    pub(super) fn other(&mut self, not: MemberId) -> MemberId {
        if self.sane() {
            let others: Vec<MemberId> = self.active().into_iter().filter(|&m| m != not).collect();
            return self.pick_or(&others, 0);
        }
        self.member()
    }

    /// A contract id: a live row when sane; otherwise a closed one, an issued
    /// id since pruned, the next id, ids past it, and the extremes.
    pub(super) fn contract(&mut self) -> ContractId {
        let st = &self.c.st;
        let next = st.next_contract;
        let live: Vec<ContractId> = st
            .contracts
            .values()
            .filter(|c| c.status == ContractStatus::Active)
            .map(|c| c.id)
            .collect();
        let closed: Vec<ContractId> = st
            .contracts
            .values()
            .filter(|c| c.status != ContractStatus::Active)
            .map(|c| c.id)
            .collect();
        if self.sane() {
            return self.pick_or(&live, next);
        }
        match self.weighted(&[20, 25, 15, 15, 10, 8, 7]) {
            0 => self.pick_or(&live, next),
            1 => self.pick_or(&closed, next),
            2 => self.rng.below(next.max(1)),
            3 => next,
            4 => next.saturating_add(1 + self.rng.below(1_000)),
            5 => u64::MAX,
            _ => 0,
        }
    }

    /// A proposal id: an open one when sane; otherwise an enacted one, one
    /// withdrawn or retired, the next id, and the extremes.
    pub(super) fn proposal(&mut self) -> ProposalId {
        let st = &self.c.st;
        let next = st.next_proposal;
        let open: Vec<ProposalId> = st.proposals.values().filter(|p| !p.enacted).map(|p| p.id).collect();
        let enacted: Vec<ProposalId> = st.proposals.values().filter(|p| p.enacted).map(|p| p.id).collect();
        if self.sane() {
            return self.pick_or(&open, next);
        }
        match self.weighted(&[20, 20, 20, 15, 15, 10]) {
            0 => self.pick_or(&open, next),
            1 => self.pick_or(&enacted, next),
            2 => self.rng.below(next.max(1)),
            3 => next,
            4 => u64::MAX,
            _ => 0,
        }
    }

    /// An amount in major units: whole cents up to 2,000 when sane; otherwise
    /// zero both ways, dust and below it, off the grid, the ingress ceiling on
    /// and off the grid, the integer extremes as floats, an amount a live row
    /// or a member's balance holds exactly, and the non-finite and negative
    /// values a wire `f64` can carry.
    pub(super) fn amount(&mut self) -> f64 {
        if self.sane() {
            return (1 + self.rng.below(200_000)) as f64 / 100.0;
        }
        let st = &self.c.st;
        let ceiling = State::from_minor(k::MAX_AMOUNT_MINOR);
        let rows: Vec<u64> = st.contracts.values().map(|c| c.outstanding).collect();
        let held: Vec<u64> = st.members.values().map(|m| m.pos).collect();
        let dust = st.params.dust;
        let row = State::from_minor(self.pick_or(&rows, 0));
        let pos = State::from_minor(self.pick_or(&held, 0));
        self.pick(&[
            0.0,
            -0.0,
            dust,
            dust / 2.0,
            dust * 1.5,
            0.001,
            0.004_999,
            0.005,
            1.0,
            0.1 + 0.2,
            ceiling,
            ceiling - 0.01,
            ceiling + 0.01,
            ceiling * 2.0,
            u32::MAX as f64,
            u64::MAX as f64,
            k::MAX_AMOUNT_MINOR as f64,
            row,
            pos,
            f64::NAN,
            -f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            -1.0,
            -0.01,
            1e300,
            -1e300,
            f64::MAX,
            f64::MIN,
            f64::MIN_POSITIVE,
            5e-324,
            f64::EPSILON,
        ])
    }

    /// A listing's share: up to three tenths when sane, so three sane entries
    /// stay inside one; otherwise one and just past it, nothing both ways,
    /// non-finite, negative and subnormal.
    pub(super) fn share(&mut self) -> f64 {
        if self.sane() {
            return (1 + self.rng.below(30)) as f64 / 100.0;
        }
        self.pick(&[
            0.0,
            -0.0,
            1.0,
            1.0 + f64::EPSILON,
            0.5,
            0.6,
            0.999_999_999,
            0.1 + 0.2,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            -0.5,
            1e300,
            5e-324,
            f64::MIN_POSITIVE,
        ])
    }

    /// A maturity in epochs: inside the chain's term and cover horizon when
    /// sane; otherwise zero, below the floor, at and past the cover horizon,
    /// at and past the maximum horizon, and the extremes.
    pub(super) fn maturity(&mut self) -> u64 {
        let p = &self.c.st.params;
        let floor = p.min_maturity_epochs;
        let cover = p.cover_horizon_epochs();
        if self.sane() {
            return floor + self.rng.below(cover.saturating_sub(floor) + 1);
        }
        self.pick(&[
            0,
            1,
            floor.saturating_sub(1),
            floor,
            cover,
            cover.saturating_add(1),
            k::MAX_HORIZON_EPOCHS,
            k::MAX_HORIZON_EPOCHS + 1,
            u32::MAX as u64,
            1 << 63,
            u64::MAX - 1,
            u64::MAX,
        ])
    }

    /// A count (a threshold, a quorum) around `sane`.
    pub(super) fn count(&mut self, sane: u32, len: u32) -> u32 {
        if self.sane() {
            return sane;
        }
        self.pick(&[0, 1, 2, 3, k::N_ARB, k::N_ARB + 1, len, len.wrapping_add(1), u32::MAX - 1, u32::MAX])
    }

    pub(super) fn mint(&mut self) -> Key {
        self.minted += 1;
        fresh_key(self.index as usize, self.minted)
    }

    /// Current member keys: every one of them claimed.
    pub(super) fn current_keys(&self) -> Vec<Key> {
        self.c.st.members.values().flat_map(|m| m.keys.iter().copied()).collect()
    }

    /// Keys parked in a rotation, waiting out its veto window.
    pub(super) fn pending_keys(&self) -> Vec<Key> {
        self.c
            .st
            .members
            .values()
            .flat_map(|m| m.pending_rotation.iter().flat_map(|p| p.new_keys.iter().copied()))
            .collect()
    }

    pub(super) fn consensus_keys(&self) -> Vec<Key> {
        self.c.st.members.values().filter_map(|m| m.consensus_key).collect()
    }

    /// Any key: a claimed one, a member key by index (stale once its holder
    /// rotated), a consensus key, a stranger's, a fresh one, one awaiting a
    /// rotation, and two constant patterns.
    pub(super) fn key(&mut self) -> Key {
        let next = self.c.st.next_member;
        match self.weighted(&[25, 10, 10, 10, 20, 15, 5, 5]) {
            0 => {
                let current = self.current_keys();
                let fresh = self.mint();
                self.pick_or(&current, fresh)
            }
            1 => key(self.rng.below(next.min(1 << 32) + 2) as usize),
            2 => consensus_key(self.rng.below(next.min(1 << 32) + 1) as usize),
            3 => stranger_key(self.rng.below(16) as u8),
            4 => self.mint(),
            5 => {
                let pending = self.pending_keys();
                let fresh = self.mint();
                self.pick_or(&pending, fresh)
            }
            6 => [0; 32],
            _ => [0x5A; 32],
        }
    }

    pub(super) fn party(&mut self) -> Party {
        if self.rng.chance(0.75) {
            Party::Member(self.member())
        } else if self.sane() {
            Party::Key(self.mint())
        } else {
            Party::Key(self.key())
        }
    }

    /// A member's first key, or a key nobody holds for an id with no row.
    pub(super) fn of(&self, id: MemberId) -> Key {
        self.c
            .st
            .members
            .get(&id)
            .and_then(|m| m.keys.first().copied())
            .unwrap_or([0xEE; 32])
    }

    /// The signers an honest client would gather for `tx`.
    pub(super) fn natural(&self, tx: &Tx) -> Vec<Key> {
        let st = &self.c.st;
        let party = |p: &Party| match p {
            Party::Member(id) => self.of(*id),
            Party::Key(k) => *k,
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

    /// The signer set: the right one when sane; otherwise none, a superset
    /// carrying a founder who can pay, a subset, garbage, duplicates, and an
    /// oversized set with the right keys buried in it.
    pub(super) fn signers(&mut self, tx: &Tx) -> Vec<Key> {
        let right = self.natural(tx);
        if self.sane() {
            return right;
        }
        match self.weighted(&[15, 10, 25, 15, 15, 10, 10]) {
            0 => right,
            1 => Vec::new(),
            2 => {
                let mut s = right;
                s.push(self.of(0));
                for _ in 0..1 + self.rng.below(3) {
                    let k = self.key();
                    s.push(k);
                }
                self.shuffle(&mut s);
                s
            }
            3 => {
                let mut s = right;
                if !s.is_empty() {
                    let i = self.rng.below(s.len() as u64) as usize;
                    s.remove(i);
                }
                s
            }
            4 => (0..1 + self.rng.below(4)).map(|_| self.key()).collect(),
            5 => {
                let mut s = right.clone();
                s.extend(right.iter().copied());
                s.push(right.first().copied().unwrap_or([0; 32]));
                s
            }
            _ => {
                let mut s: Vec<Key> = (0..64).map(|_| self.key()).collect();
                s.extend(right);
                self.shuffle(&mut s);
                s
            }
        }
    }
}
