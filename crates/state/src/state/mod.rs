//! The ledger state and its per-epoch machinery.

use std::collections::{BTreeMap, BTreeSet};

use edet_kernel::constants as k;
use edet_kernel::flow;

use crate::journal::Journal;
use crate::params::Params;
use crate::types::*;

pub(crate) use cover::CoverReader;
pub use cover::{CoverCache, CoverCounts, STRIKES_CAP};

mod accounts;
mod amounts;
mod capacity;
mod cover;
mod holds;
mod rescale;
mod roll;
mod seats;
#[cfg(test)]
mod tests;

#[cfg(test)]
thread_local! {
    /// Reach cuts read with no limit (`State::seed_reach_minor`): what the
    /// gate's probes read.
    pub(crate) static REACH_CUTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Accounts `State::lifted` read for their pairs.
    pub(crate) static LIFTED_VISITS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct State {
    pub params: Params,
    pub epoch: u64,
    pub members: Journal<MemberId, crate::shared::Shared<Member>, true>,
    pub next_member: MemberId,
    pub key_index: Journal<Key, MemberId, true>,
    /// **The members that may hold a key outside `key_index`**, a consensus
    /// key or one a rotation parked (`journal::ClaimedKeys`): derived, a cost
    /// and never a rule, and not in the encoding.
    #[serde(skip)]
    pub claimed: crate::journal::ClaimedKeys,
    /// **The cover index** (`flow::index`): every account's level from the
    /// seed members with room, so a cover search finds the routes into its
    /// buyer without building the ledger. Derived, exact or absent, a cost and
    /// never a rule, and not in the encoding (`state::cover`).
    #[serde(skip)]
    pub cover: CoverCache,
    /// What creditors have staked on each other, in minor units.
    ///
    /// This is the whole reputation system. An edge is not volume traded —
    /// settlement takes two signatures and no delivery, so volume is free to
    /// fabricate — but what a creditor put behind the debtor, capped by the
    /// creditor's own capacity at the moment they accepted.
    pub edges: crate::journal::Stakes,
    /// Flow held against outstanding covered credit, in minor units. A unit of
    /// standing backs one obligation at a time.
    ///
    /// The TOTAL: every fixed hold (`Contract.held`) and the pool below.
    pub reserved: Journal<(usize, usize), u64>,
    /// Flow drawn through each seed member's seed arc, in minor units.
    ///
    /// The seed arc is a real arc of the network and it is shared by every
    /// debtor that seed member backs. Leaving it uncharged is the difference
    /// between a bound and a suggestion: reservations recorded against
    /// distinct stake edges never meet, so one declared seed is lent once
    /// per debtor — measured at 250,000 against a true cut of 2,500 with a
    /// hundred of them.
    ///
    /// It is also the community's outstanding covered credit, since every
    /// covered unit crosses exactly one seed arc (§Verification invariant 2), and the
    /// floor a withdrawal may not go below (§Stability, invariant 5).
    pub committed: flow::Committed,
    /// **The pool**: the part of `reserved` that carries every live covered
    /// obligation of a debtor who declares no seed, as one flow naming no
    /// obligation. It delivers to each such debtor the sum of `Contract.pooled`
    /// over its claims, and a later request may rearrange it along reverse arcs
    /// (`flow::reserve_pooled`), so no request is refused that some arrangement
    /// of the live credit could carry and the total a region reaches does not
    /// depend on the order it borrowed in. What stays out of it, as fixed
    /// holds, is what must not move: a seed member's own debt, which a reversal
    /// could feed from its own seed, and every default, whose hold names who
    /// absorbed the loss.
    #[serde(default)]
    pub pool_reserved: Journal<(usize, usize), u64>,
    /// The pool's part of `committed`.
    #[serde(default)]
    pub pool_committed: flow::Committed,
    /// Flow the live seats hold on stake arcs, minor units.
    ///
    /// **The write layer's reservation map, and capacity never reads it.** A
    /// row is a stock and its price is a reservation no transition releases:
    /// `Member.seat` names the arcs, this is their sum, and the one thing that
    /// gives one back is the sweep retiring a row that holds nothing, owes
    /// nothing and is named by nothing (`apply::retire_empty_rows`).
    ///
    /// An arc may decay BELOW what this holds, and that is deliberate rather
    /// than an oversight. `flow::decay` floors an edge at its CREDIT
    /// reservation and at nothing else, so the stake behind a seat fades like
    /// any other; the residual clamps at zero (`Network::build` reads
    /// `w.saturating_sub(held)`) and the seat is still spent. Flooring the
    /// arc here instead would hand a sponsor 500.00 of permanent capacity for
    /// 25 seats, which is the exploit rather than the fix — so invariant 7
    /// deliberately does NOT claim `seat_reserved <= edges`.
    #[serde(default)]
    pub seat_reserved: Journal<(usize, usize), u64>,
    /// Flow the live seats hold on seed arcs, minor units. Its total is one
    /// seat unit per row that carries a `seat`, which is what invariant 7
    /// conserves — and the ceiling the community reaches is
    /// `Σ seed / unit` rows, after which nobody seats until a ceremony
    /// raises the seed.
    #[serde(default)]
    pub seat_committed: flow::Committed,
    /// The seed members and the seed each has declared, in minor units.
    /// **Every unit of it arrived through a ceremony**: genesis, or a seed
    /// amendment the community endorsed (§Governance). There is no other door.
    ///
    /// A seed member is a member who has accepted a liability: if the members
    /// they back fail, this much of the loss is theirs. It is not a rank and
    /// not a privilege, and the set is deliberately OPEN — a community whose
    /// credit could only ever originate with its founders would wind down as
    /// they aged out. What opens it is `seed::enact`, not `DeclareSeed`:
    /// `DeclareSeed` may only ever LOWER a declaration.
    ///
    /// **A declaration made against capacity the community itself conferred
    /// would be hollow cover**, which is why there is no door for one.
    /// Such a declaration becomes a source arc feeding the next member's
    /// capacity, which becomes their declaration: a seed of 100 and twelve
    /// joiners wash-backing each other reach a declared 204,900 between them,
    /// every unit of it a source arc, and the ledger then issues — LABELLED
    /// COVERED — 204,800 of credit to accounts the coalition controls, with
    /// every invariant satisfied. The consolation that suggests itself ("what
    /// those twelve can owe together stays at 100") is a statement about the
    /// DECLARERS as a set and says nothing about the sybils they back, which
    /// is who the credit goes to. `tests/adversarial.rs` measures both halves.
    ///
    /// Three properties make the set safe to leave open, and all three are
    /// arithmetic rather than policy. Seed bounds the AGGREGATE, so a
    /// seed member who backs twenty accounts still risks only what they
    /// declared. A coalition cannot seed itself, because capacity draws
    /// seed only from seed members OUTSIDE the set being measured. And a
    /// coalition cannot seed the accounts it CONTROLS either, because
    /// nothing the ledger itself confers can become a seed.
    ///
    /// So this is the community's real covered credit, and `external_seed`
    /// reads exactly this map. A separate field recording which part of it was
    /// external could never differ from it, and a fact stored twice is a fact
    /// that can drift.
    pub seed_members: BTreeMap<MemberId, u64>,
    /// External seed admitted by amendment in the open epoch, minor units;
    /// reset at the boundary. The epoch's rate bound is measured against it
    /// (`crate::seed`).
    #[serde(default)]
    pub seed_amended_this_epoch: u64,
    pub contracts: crate::journal::Book,
    pub next_contract: ContractId,
    /// Forfeited operation bonds, keyed by the member that forfeited them.
    ///
    /// **`bond_headroom` consumes this, and that is the whole of the sanction**
    /// a forfeiture is a reservation that never returns. It was the loss
    /// pool's first-loss layer, and when the pool was retired (§Recourse) this became
    /// a number nothing read — while `forfeit_bonds` handed the headroom back on
    /// the spot, which made the "sanction" a release. Measured then: an abuser
    /// forfeited 2500, its headroom went 0 → 2231, and it wrote 22 more
    /// transitions at once.
    ///
    /// Nothing is minted, nobody is owed it, and no position anywhere improves,
    /// so `prop:no-rent` is intact. It is not absorbing either: the free
    /// allowance survives, the recovery path is priced at zero, and the way back
    /// is the model's own — outgrow it.
    ///
    /// Held per member, not as a scalar, because the amount is a *potential*
    /// obligation of a named abuser rather than a fund. `BTreeMap` so any
    /// future draw order is deterministic across validators.
    pub forfeit_reserve: BTreeMap<MemberId, u64>,
    /// **The reserve**, minor units: negative debt nobody holds — what seed
    /// members paid back on the legs the levy lent them (`Owed::Levy`,
    /// `sale::receive`), by their own sales or their defaulters' payments on
    /// the pieces, what would have reached an exited row (`sale::receive`,
    /// `sale::pay_unstaked`), the negative debt a suspended member gives up as
    /// it exits (`apply::exit`) and a closed corridor's row holds
    /// (`corridor::sweep_row`) — so it counts beside every
    /// holder's in the conservation the audit asks (`invariants`). It has two
    /// uses and no other: at each boundary it pays back the holders a levy
    /// took from, by tally (`sale::hand_back`), and then it lends the legs
    /// that fell due before any holder is touched (`sale::levy_legs`). What it
    /// holds past a boundary is what nobody was owed back. Cover is priced by
    /// nothing, so nothing else reaches it. It belongs to nobody, earns nobody
    /// anything and scales with the balances at a re-denomination
    /// (`State::rescale_balances`).
    #[serde(default)]
    pub recovered: u64,
    pub proposals: Journal<ProposalId, Proposal>,
    pub next_proposal: ProposalId,
    /// Validator voting power (consensus driver reads this at epoch
    /// boundaries; changes are governance transitions).
    pub validators: BTreeMap<MemberId, u64>,
    /// Binds every signed payload (transactions via `SignedTx::id`,
    /// consensus messages via `engine_context::sign_bytes`) to THIS network,
    /// so a signature produced against one edet chain is never valid on
    /// another — the dev/testnet genesis derives its keys from published entropy
    /// (`block::dev_secret`), so without this a transaction signed against a
    /// testnet would be byte-identical to one signed against a real network
    /// sharing a founder's identity. Part of the replicated, hashed state,
    /// so every honest node agrees on it by construction — it is genesis
    /// data, not something a running network can quietly change.
    pub chain_id: String,
    /// Ids of transactions already applied — the replay defence — bucketed by
    /// the epoch after which each may be forgotten (`not_after_epoch -> ids`).
    ///
    /// `apply` records an id here BEFORE dispatch, unconditionally (see its
    /// doc comment), and refuses one already present. The bucketing is the
    /// bound: `begin_block` drops every bucket whose key falls behind the
    /// epoch it just closed, so this holds at most one
    /// `MAX_TX_LIFETIME_EPOCHS` window rather than the whole chain's history.
    ///
    /// **One structure, because the window is inside the digest.** An
    /// envelope's `not_after_epoch` is covered by the digest that names it
    /// (`SignedTx::id`), so an id can only ever have been recorded in the one
    /// bucket its own window names, and the replay test is a single lookup
    /// there (`is_applied`). A flat set beside this would answer the same
    /// question at the same cost, be hashed into the state root a second
    /// time, and be a fact stored twice — which is a fact that can drift.
    ///
    /// One leaf per bucket in the root's `Replay` section, over the fixed
    /// window `[epoch, epoch + MAX_TX_LIFETIME_EPOCHS]`, so a recorded id
    /// rehashes the epoch it expires in and nothing else.
    pub applied_by_expiry: Journal<u64, BTreeSet<[u8; 32]>>,
    /// The `now_secs` of the most recent `begin_block` that did work. Makes
    /// the epoch-advance clamp a per-BLOCK bound instead of a per-call one —
    /// see `begin_block`. Replicated (every node processes the same block
    /// stream, so every node holds the same value) and therefore part of the
    /// state hash, like every other field here.
    pub last_begin_secs: u64,
    /// **The days the chain did not run**: one entry per outage, keyed by the
    /// first LEDGER epoch after it, valued at the days paused CUMULATIVELY
    /// from that epoch on (`begin_block`, `calendar_epoch`).
    ///
    /// The ledger's epoch counts the days the chain ran. A calendar day in
    /// which no block committed is not a ledger day: an idle chain commits an
    /// empty block about once a second, so a day with none is a halt, and the
    /// block that resumes advances the ledger one epoch, not the days missed.
    /// So every clock stamped in ledger epochs pauses with the chain and no
    /// row is written for it: maturities, the levy's slices, a listing's
    /// run-down, the vote's lapse, decay, every window. What this records is
    /// what turns a ledger epoch back into a day.
    ///
    /// **A stock no bond prices, because only a whole day of no blocks
    /// writes an entry**: one per outage, each costing at least a calendar
    /// day with nothing committed, so the map is bounded by the days the
    /// chain did not run, and no transition reaches it.
    #[serde(default)]
    pub pauses: BTreeMap<u64, u64>,
    /// **The ledger epoch the chain started running at**: the epoch the
    /// first block that reached the wall clock left it at (`begin_block`, the
    /// advance that stamps a ceremony's rows), 0 until then. No transition
    /// reads it: the views read it to tell a term the chain ran whole from one
    /// it started inside (`State::last_term_ran`), so a sales figure is never
    /// served for a term before the chain existed. A re-founded chain copies
    /// it with the state.
    #[serde(default)]
    pub started_epoch: u64,
    /// **The corridors to other chains**, by the partner's chain id: each one
    /// row of this ledger, the partner's recorded validator set and the two
    /// numbered sequences that cross it (`Corridor`, `corridor`). **A section
    /// of the root, one leaf per corridor keyed by its row**
    /// (`root::Section::Corridors`), journaled by partner so a block rehashes
    /// the corridors it moved and no other; each leaf O(a window plus the
    /// sends in flight), the sends' records being their contract rows'.
    #[serde(default)]
    pub corridors: Journal<String, Corridor>,
    /// The per-chain secret every state-root leaf is salted from
    /// (`root::leaf_salt`, the paper's §Implementation).
    ///
    /// Genesis data, like `chain_id`: every validator must hold the identical
    /// value or they compute different roots and the chain cannot agree. It
    /// never appears as a leaf VALUE — an inclusion proof for it would hand
    /// over the secret that keeps every other leaf unguessable — but it is
    /// committed to transitively, since every leaf's salt derives from it.
    ///
    /// Secret from anyone who was not given the ledger, not from members:
    /// validators and full nodes hold it, and the read views already
    /// gives validators blanket visibility. What it defends is the sibling
    /// hashes travelling inside somebody else's inclusion proof, whose
    /// preimages (amounts, ids, statuses) are otherwise a small enough space
    /// to brute-force.
    pub root_salt: [u8; 32],
}

impl Default for State {
    fn default() -> Self {
        State {
            params: Params::default(),
            epoch: 0,
            members: Default::default(),
            next_member: 0,
            key_index: Default::default(),
            claimed: Default::default(),
            cover: Default::default(),
            edges: Default::default(),
            reserved: Default::default(),
            committed: Default::default(),
            pool_reserved: Default::default(),
            pool_committed: Default::default(),
            seat_reserved: Default::default(),
            seat_committed: Default::default(),
            seed_members: BTreeMap::new(),
            seed_amended_this_epoch: 0,
            contracts: Default::default(),
            next_contract: 0,
            forfeit_reserve: BTreeMap::new(),
            recovered: 0,
            proposals: Default::default(),
            next_proposal: 0,
            validators: BTreeMap::new(),
            chain_id: "edet-dev".to_string(),
            applied_by_expiry: Default::default(),
            last_begin_secs: 0,
            pauses: BTreeMap::new(),
            started_epoch: 0,
            corridors: Default::default(),
            root_salt: DEV_ROOT_SALT,
        }
    }
}

/// The tag an account address is hashed under (`State::address_of`).
pub const ADDRESS_DOMAIN: &[u8] = b"edet-addr-v4";

/// The state-root salt a dev/test chain uses (`root_salt`). Published, like
/// every other dev secret in this tree (`block::dev_secret`), because a dev
/// chain's privacy is already nil and a fixed value keeps dev roots
/// reproducible across runs. A real genesis draws 32 random bytes instead —
/// `edet-node genesis init`.
pub const DEV_ROOT_SALT: [u8; 32] = *b"edet-dev-root-salt-v1___________";

/// The total and the pool, owned: a copy a question is asked on, since
/// `dispatch` has no rollback and a gate must not write.
struct Holds {
    held: flow::Flow,
    pool: flow::Flow,
}

impl State {
    /// **Every index a stale reading left, rebuilt**: the stakes' backers, the
    /// contract book's rows, the claimed keys. None of them answers anything
    /// (`journal::Stakes`), so this moves no consensus state; a stale one — off
    /// a snapshot, or after a pass over the edges — costs one walk here rather
    /// than the whole ledger on every query that would have read it. Run at
    /// every block's start and before every audit (`invariants::audit_with_cache`):
    /// a state just read off a snapshot audited with its indexes stale rebuilt
    /// a pool backers map per debtor the pool serves, 75 s at 500,000 accounts.
    pub fn index_in_step(&mut self) {
        if self.edges.needs_reindex() {
            self.edges.reindex();
        }
        if !self.contracts.is_indexed() {
            self.contracts.reindex();
        }
        if !self.claimed.is_indexed() {
            self.claimed.reindex(self.members.values().map(|m| &**m));
        }
    }

    /// Advance to the ledger epoch of `now_secs` — its calendar day
    /// (`k::epoch_at`) less the days the chain did not run (`pauses`) —
    /// closing intermediate epochs (clock, counters) and recomputing the
    /// network quantities at each boundary.
    ///
    /// `target` is clamped to `self.epoch + MAX_EPOCH_ADVANCE_PER_BLOCK`
    /// regardless of how far `now_secs` claims to be — this function stays
    /// infallible (it is called from `apply`, deep inside the commit path,
    /// where returning an error would need a large refactor) and clamping is
    /// the correct behaviour for a safety net: applying a block can never
    /// hang the process no matter what timestamp it carries, it can only
    /// under-advance the epoch. In a healthy network this branch never
    /// fires — `crate::block`'s validity rule rejects any block whose
    /// timestamp would demand it, before this ever runs. See the constant's
    /// own doc comment for why the bound is unreachable in practice.
    ///
    /// The early return is what makes that clamp a PER-BLOCK bound rather than
    /// a per-call one, and it is load-bearing. `apply` calls `begin_block`
    /// again for every transaction, on top of the once-per-block call
    /// `Replica::apply_block_to` already makes. Before the clamp existed that
    /// redundancy was free: an unclamped target is a fixed function of
    /// `now_secs`, so repeat calls with the same timestamp found `self.epoch`
    /// already at the target and did nothing. The clamp broke that, because
    /// `self.epoch + MAX` is a MOVING target — each repeat call could
    /// re-clamp and grind through another full allowance, making the true
    /// bound `(N_txs + 1) x MAX_EPOCH_ADVANCE_PER_BLOCK` and handing an
    /// attacker back a block-size-scaled version of the very hang the clamp closes
    /// (measured: 2000 trivial transactions and `u64::MAX` drove the epoch to
    /// 2001x the ceiling and took 42s for ONE block). Skipping a repeat call
    /// for a timestamp already processed restores the no-op property the
    /// clamp accidentally removed, and does it here — in the structural
    /// layer — so it holds however many times, and from wherever, this is
    /// called. Do not "optimise" this check away.
    pub fn begin_block(&mut self, now_secs: u64) {
        self.index_in_step();
        if now_secs == self.last_begin_secs {
            return;
        }
        // **A calendar day with no block is not a ledger day.** An idle chain
        // commits an empty block about once a second, so where the previous
        // block had caught up with the wall clock and this one falls more
        // than a day after it, every day between had no block: the chain was
        // halted, and the ledger resumes at the epoch after the one it
        // stopped in (`pauses`). So nothing stamped in ledger epochs moves
        // across a halt — no row falls due, no slice is lent, no negative
        // debt runs down, no vote lapses, no stake decays — and a halt by a
        // third of the voting power is a pause for everybody, that third
        // included, postponing nothing relative to anything else.
        //
        // Caught up means the ledger stood at the calendar day of the
        // previous block less the days already paused. A fresh chain's climb
        // (epoch 0, `MAX_EPOCH_ADVANCE_PER_BLOCK` a block) has not caught up
        // until it reaches the day, so a gap during it pauses nothing; nor
        // does a state no block has opened (`last_begin_secs` 0, and
        // `epoch_at(0)` is 0, which a fixture's epoch may equal). Caught up,
        // the target is exactly `epoch + 1`.
        let cal_now = k::epoch_at(now_secs);
        let cal_prev = k::epoch_at(self.last_begin_secs);
        let paused = self.paused_days();
        let caught_up = self.last_begin_secs != 0 && self.epoch.saturating_add(paused) == cal_prev;
        if caught_up && cal_now > cal_prev.saturating_add(1) {
            let dead = cal_now - cal_prev - 1;
            self.pauses.insert(self.epoch.saturating_add(1), paused.saturating_add(dead));
        }
        self.last_begin_secs = now_secs;
        let raw_target = cal_now.saturating_sub(self.paused_days());
        let target = raw_target.min(self.epoch.saturating_add(k::MAX_EPOCH_ADVANCE_PER_BLOCK));
        let advanced = self.epoch < target;
        let from = self.epoch;
        while self.epoch < target {
            // A row this pass would leave as it stands is not written, so a
            // copy of the ledger that shares it, or the chunk it sits in, goes
            // on sharing it (`crate::shared`, `ChunkMap::update_where`): most
            // rows at most boundaries.
            let moves = |_: &MemberId, m: &crate::shared::Shared<Member>| {
                m.rep.d_in_minor != 0
                    || m.rep.d_out_minor != 0
                    || m.bond_denied_this_epoch
                    || m.bond_saturated_epochs != 0
                    || m.bond_free_used != 0
            };
            self.members.update_where(moves, |_, m| {
                let m = &mut **m;
                m.rep.d_in_minor = 0;
                m.rep.d_out_minor = 0;
                // Fold the epoch's denial record into the saturation counter
                // BEFORE clearing it: a member denied at any point in the
                // closing epoch advances toward forfeiture, and one that was
                // never denied resets to zero outright. The reset is what
                // keeps an honest burst — throttled for one epoch, clear the
                // next — from ever accumulating toward a sanction.
                if m.bond_denied_this_epoch {
                    m.bond_saturated_epochs += 1;
                } else {
                    m.bond_saturated_epochs = 0;
                }
                m.bond_denied_this_epoch = false;
                m.bond_free_used = 0;
            });
            self.epoch += 1;
            self.seed_amended_this_epoch = 0;
            // Standing fades unless trade renews it. Never below what is
            // reserved: the debt did not shrink because the evidence aged, so
            // the collateral behind it may not either.
            let (num, den) = self.params.decay_ratio();
            let (edges, parts) = self.edges.shrink_mut();
            flow::decay(edges, parts, &self.reserved, num, den);
            self.prune_expired_applied_ids();
        }
        // **A ceremony's rows sign at the block that reaches the wall
        // clock.** Genesis seats them at epoch 0 and a fresh chain climbs
        // `MAX_EPOCH_ADVANCE_PER_BLOCK` epochs a block until it catches up,
        // some 20,000 epochs over its first blocks: stamped at the first of
        // them, every founder would read as silent by the last. So the first
        // advance that reaches its target unclamped stamps every row still at
        // 0 (`Member.last_signed_epoch`), and until then 0 reads as signing
        // now (`vote_lapses_at`). Any later row is stamped by the trade that
        // seats it, so this finds nothing after the climb.
        if advanced && target == raw_target {
            let unstamped: Vec<MemberId> = self
                .members
                .values()
                .filter(|m| m.last_signed_epoch == 0)
                .map(|m| m.id)
                .collect();
            let epoch = self.epoch;
            for id in unstamped {
                if let Some(m) = self.members.get_mut(&id) {
                    m.last_signed_epoch = epoch;
                }
            }
            // The same advance is the day the chain started running, once.
            if self.started_epoch == 0 {
                self.started_epoch = epoch;
            }
        }
        // The permissionless cranks, run by the epoch itself rather than by
        // whoever happens to care (`apply::sweep_cranks`, the paper's §Recourse).
        //
        // ONCE, after the loop, and never inside it: a fresh chain closes up
        // to `MAX_EPOCH_ADVANCE_PER_BLOCK` epochs in a single block while its
        // clock catches up with the wall, and a per-epoch sweep would walk the
        // contract book ten thousand times for one block. Expiry is a
        // comparison against the epoch this call ends at, so one pass at the
        // end sees exactly what every intermediate pass would have seen, and
        // the bond-saturation counters the second half reads are folded by the
        // loop above before it runs.
        if advanced {
            crate::apply::sweep_cranks(self, from);
            // **After the sweep, never before it.** `release_bonds` inside the
            // loop above hands every bond back before `ForfeitBonds` looks, and
            // at the genesis release period of one epoch that makes forfeiture
            // unreachable outright: a member saturated for seven consecutive
            // epochs, re-exhausting its headroom every one of them, keeps
            // `forfeit_reserve` empty throughout and goes on writing 21 to 24
            // transitions an epoch for ever.
            //
            // Moving it out of the loop changes nothing about which bonds
            // release. The cutoff is `epoch + 1` and the map is keyed by release
            // epoch, so one pass at the epoch this call ends at hands back
            // exactly what a pass per epoch would have — the same argument that
            // puts `sweep_cranks` here rather than inside the loop.
            self.release_bonds();
            // What a veto, a finalize, a retired key or an exit left in the
            // claimed-keys index goes with the epoch: one walk a boundary.
            self.claimed.reindex(self.members.values().map(|m| &**m));
        }
        if self.edges.needs_reindex() {
            self.edges.reindex();
        }
        if !self.contracts.is_indexed() {
            self.contracts.reindex();
        }
    }

    /// **The days the chain has not run since genesis**: the last entry of
    /// `pauses`, or none.
    pub fn paused_days(&self) -> u64 {
        self.pauses.last_key_value().map_or(0, |(_, &days)| days)
    }

    /// **The calendar day ledger epoch `e` fell on**, the one conversion from
    /// a ledger epoch to a day (`k::epoch_start` of it is the second it began):
    /// `e` plus the days paused before it. An epoch later than the current one
    /// is projected with every pause so far and none more, since nobody knows
    /// whether the chain will halt again.
    pub fn calendar_epoch(&self, e: u64) -> u64 {
        e.saturating_add(self.pauses.range(..=e).next_back().map_or(0, |(_, &days)| days))
    }

    /// The first second of ledger epoch `e`: `k::epoch_start` of the day it
    /// fell on (`calendar_epoch`).
    pub fn epoch_start(&self, e: u64) -> u64 {
        k::epoch_start(self.calendar_epoch(e))
    }

    /// **The ledger epoch calendar day `day` belongs to**, the inverse of
    /// `calendar_epoch`: the day less the days paused before it, and for a
    /// day of a halt, the epoch the chain stopped in, since no ledger day
    /// passed until it resumed. A day not reached yet is projected with
    /// every pause so far.
    pub fn ledger_epoch_on(&self, day: u64) -> u64 {
        let mut before = 0u64;
        for (&from, &days) in &self.pauses {
            if day < from.saturating_add(before) {
                break;
            }
            if day < from.saturating_add(days) {
                return from.saturating_sub(1);
            }
            before = days;
        }
        day.saturating_sub(before)
    }

    /// Drop every applied transaction id whose claimed validity window
    /// (`not_after_epoch`) is now behind the just-closed epoch. Run once per
    /// epoch closed inside `begin_block`'s loop (not once per call) so a
    /// single block that closes many epochs at once still prunes every
    /// bucket that falls due along the way, not just the final one.
    ///
    /// Safe to prune the moment a bucket's key is `< self.epoch`: `apply`
    /// independently refuses `not_after_epoch < state.epoch` as
    /// `ET_TX_EXPIRED`, so once an id's window has elapsed it could never
    /// have been successfully replayed anyway — forgetting it here does not
    /// reopen a hole, it only stops paying to remember something the expiry
    /// check would refuse regardless. This is the load-bearing interaction
    /// between the two mechanisms: the set bounds membership cost, the
    /// window bounds correctness once membership is forgotten.
    fn prune_expired_applied_ids(&mut self) {
        let stale: Vec<u64> = self.applied_by_expiry.range(..self.epoch).map(|(&k, _)| k).collect();
        for k in stale {
            self.applied_by_expiry.remove(&k);
        }
    }

    /// Record that `tx_id` has been applied, retained until
    /// `not_after_epoch` (inclusive) has fully elapsed. Called from `apply`
    /// UNCONDITIONALLY, before dispatch — see that function's doc comment for
    /// why a transaction that goes on to fail must still be recorded.
    pub(crate) fn record_applied(&mut self, tx_id: [u8; 32], not_after_epoch: u64) {
        self.applied_by_expiry.entry(not_after_epoch).or_default().insert(tx_id);
    }

    /// Whether this envelope has already been applied.
    ///
    /// One bucket, never a scan: the digest that produced `tx_id` covers
    /// `not_after_epoch`, so no other bucket could hold it.
    pub fn is_applied(&self, tx_id: &[u8; 32], not_after_epoch: u64) -> bool {
        self.applied_by_expiry
            .get(&not_after_epoch)
            .is_some_and(|ids| ids.contains(tx_id))
    }

    /// How many ids the replay cache is holding, across every live bucket.
    /// What a probe about the cost of a write reads.
    pub fn applied_count(&self) -> usize {
        self.applied_by_expiry.values().map(|ids| ids.len()).sum()
    }

    /// Undo one `record_applied`, for an envelope that turned out to authorise
    /// nothing (`apply`'s `ET_MEM_NOT_SIGNER` release — see its note on why
    /// that case, and only that case, may be released).
    ///
    /// An emptied bucket is removed rather than left behind: an absent
    /// bucket and an empty one commit to the same leaf, so leaving it would
    /// be a row nothing reads, and the whole point of the window is that the
    /// cache holds only what it must.
    pub(crate) fn forget_applied(&mut self, tx_id: &[u8; 32], not_after_epoch: u64) {
        if let Some(bucket) = self.applied_by_expiry.get_mut(&not_after_epoch) {
            bucket.remove(tx_id);
            if bucket.is_empty() {
                self.applied_by_expiry.remove(&not_after_epoch);
            }
        }
    }

    /// Return every operation bond whose release epoch has arrived.
    ///
    /// Run once per epoch closed inside `begin_block`'s loop, not once per
    /// call, so a block that closes several epochs at once returns every bond
    /// that fell due along the way rather than only the last epoch's. A bond
    /// that failed to release would be indistinguishable from a fee, which is
    /// the one thing this mechanism must never become.
    fn release_bonds(&mut self) {
        // Split at `epoch + 1`, not at `epoch`: a bond keyed to release AT
        // this epoch is due NOW, so it must fall on the released side. Using
        // `epoch` here holds every bond exactly one epoch too long, which for
        // the default `T_b = 1` means bonds that never release at all —
        // silently turning the reservation into a fee.
        let cutoff = self.epoch.saturating_add(1);
        // A row with nothing to release is not written, so a copy of the
        // ledger that shares it, or the chunk it sits in, goes on sharing it
        // (`crate::shared`, `ChunkMap::update_where`).
        let due = |_: &MemberId, m: &crate::shared::Shared<Member>| {
            m.bonds.first_key_value().is_some_and(|(&at, _)| at < cutoff)
        };
        self.members.update_where(due, |_, m| {
            let m = &mut **m;
            // `split_off` hands back everything at or above the cutoff (the
            // bonds still held); what stays behind is the release.
            let still_held = m.bonds.split_off(&cutoff);
            m.bonds = still_held;
        });
    }

    /// **The most member ids a ledger may have issued**, `next_member`'s
    /// ceiling: every flow the ledger builds is sized by its id space
    /// (`flow_n`), so a state naming more is refused by the audit before
    /// anything is built (`invariants::id_space_holds`). One account per
    /// person, each seated by a bonded trade, puts a lawful ledger nowhere
    /// near it; a snapshot that names more is one somebody wrote by hand.
    pub const MAX_MEMBER_IDS: MemberId = 1 << 32;

    /// Flow indices are member ids. Ids are dense from zero and never reused,
    /// so the ledger's own identifier IS the graph index and no side table can
    /// drift out of step with the member map.
    pub fn flow_n(&self) -> usize {
        self.next_member as usize
    }

    /// The seed members and their seeds, in the shape the kernel takes.
    ///
    /// Built in `BTreeMap` order, so the flow network is a function of state
    /// rather than of insertion history — one half of §Implementation's determinism, the
    /// other being that nothing here touches floating point.
    ///
    /// Every declared seed appears, whatever the seed member's STATUS. A
    /// seed is an accepted liability, not a privilege, and suspending a
    /// member does not release the credit already standing on them — the same
    /// reason §Stability floors a withdrawal at the committed flow. Suspension revokes
    /// origination, which `capacity_of` enforces on the borrowing side.
    fn seeds(&self) -> Vec<(usize, u64)> {
        self.seed_members.iter().map(|(&id, &seed)| (id as usize, seed)).collect()
    }

    /// The seed members as NEW cover reads them: each declared seed net
    /// of what its declarer itself owes.
    ///
    /// **A seed member's failure is bounded by its seed only if an unpaid
    /// loss consumes it.** A default lands the creditor's claim on the
    /// seed member as an uncovered leg (`loss::substitute`) and leaves the
    /// seed committed on the subrogated claim until the defaulter repays. But
    /// a repayment is two signatures and the ledger sees no delivery, and after
    /// substitution the seed member IS the creditor: a seed member and its own
    /// defaulter can record a repayment with nothing delivered, the committed
    /// flow comes back, and the same
    /// seed covers the next honest seller while the leg owed to the last one
    /// is never paid. Measured with the gross reading: a seed of 2,500 took
    /// 10,000 from four sellers in four rounds, every one of them told the
    /// credit was covered (`tests/loss.rs`).
    ///
    /// Netting what the declarer owes closes it where the loss is recorded:
    /// the leg is the seed member's debt, so a seed whose losses are unpaid
    /// covers nothing new until they are paid, and every unit of loss a
    /// seed member leaves unpaid is a unit it cannot cover again. It is the
    /// netting the write floor already applies (`bond_headroom`: what a member
    /// has to lose, net of what they owe), taken on the credit reading.
    ///
    /// **One loss is netted once.** A default leaves two marks on its seed
    /// member: the subrogated piece's hold, still on the seed arc until the
    /// defaulter pays, and the leg, owed until the seed member pays. They are
    /// the same loss — what the defaulter pays on the piece reaches the seed
    /// member and pays the leg — so netting the leg beside the hold covered
    /// `seed − 2X` for a loss of `X`. Each pair the member keeps
    /// (`Member.legs`) is added back by its overlap, the smaller of what the
    /// leg still owes and what the piece still holds on this member's arc
    /// (`leg_overlap`): while both stand the loss counts once, as the hold;
    /// once the defaulter has paid, the unpaid leg; once the leg is paid, the
    /// hold. Per pair, never per member: a member's legs and holds summed
    /// apart would pair the leg of one default with the hold of another.
    ///
    /// Only NEW cover reads this. The gross cut the audit states the bound
    /// against, the write floor and the seat layer read the declaration
    /// (`seeds`), and a hold a transition re-takes after releasing it reads the
    /// declaration too (`reserve_capacity_again_minor`): the audit must not
    /// fail a block for a liability that arose after the credit it bounds, and
    /// a claim already covered must not fall to the uncovered tier because its
    /// seed member borrowed since.
    ///
    /// **And the room a default holds clears as its leg is paid**: what a
    /// piece holds on a seed arc past what its leg still owes is lifted from
    /// that arc for new cover (`State::lifted`), so a seed member's room is
    /// its declaration less what it owes and what it covers today, and not
    /// less what its defaulters have not yet paid back. The piece's hold
    /// stays where it is, so the defaulter's standing, and whatever was
    /// staked through it, stays consumed until the defaulter pays.
    pub fn seed_available(&self) -> Vec<(usize, u64)> {
        let lifted = self.lifted_by_seed();
        self.seed_members
            .iter()
            .map(|(&id, &seed)| {
                let (owed, overlap) = self.members.get(&id).map_or((0, 0), |m| (m.debt_out, self.leg_overlap(id, m)));
                let lift = lifted.get(&(id as usize)).copied().unwrap_or(0);
                (id as usize, seed.saturating_sub(owed.saturating_sub(overlap)).saturating_add(lift))
            })
            .collect()
    }

    /// **What a default no longer charges its seed**: per piece, the part of
    /// its hold its leg no longer owes, spread over the seed arcs the hold
    /// stands on in proportion to what each carries (`loss::allocate`). The
    /// piece and its leg are one loss, and the leg is the seed member's (or
    /// the inviter's) own debt for it: paid, by its sales, by the defaulter's
    /// payment on the piece or by a balance at the substitution, the
    /// community is whole, and what the piece still holds is the defaulter's
    /// standing kept consumed, which no longer stands against the seed. What
    /// the levy LENT is no payment: the leg still owes it. Read off the pairs
    /// (`Member.legs`), which stand while their piece holds anything
    /// (`apply::drop_settled_legs`).
    ///
    /// **The holders are read off the book, never off every account**: a
    /// pair's leg is a row booked owed to the community or the levy, its
    /// debtor the pair's holder (`journal::Book::community_rows`), and every
    /// purchase and every block's audit reads the seed. Walked whole only
    /// while the book's index is stale; in ascending holder either way, the
    /// order the walk takes, and a debug build holds the two equal.
    pub(crate) fn lifted(&self) -> BTreeMap<ContractId, Vec<(usize, u64)>> {
        let out = match self.contracts.community_rows() {
            Some(rows) => {
                let holders: BTreeSet<MemberId> =
                    rows.filter_map(|id| self.contracts.get(&id)).map(|c| c.debtor).collect();
                self.lifted_over(holders.iter().filter_map(|id| self.members.get(id).map(|m| &**m)), true)
            }
            None => self.lifted_over(self.members.values().map(|m| &**m), true),
        };
        debug_assert_eq!(
            out,
            self.lifted_over(self.members.values().map(|m| &**m), false),
            "the book's index missed a pair"
        );
        out
    }

    /// `lifted` over the pairs of `holders`, in the order given.
    fn lifted_over<'a>(
        &self,
        holders: impl Iterator<Item = &'a Member>,
        #[allow(unused_variables)] counted: bool,
    ) -> BTreeMap<ContractId, Vec<(usize, u64)>> {
        let live =
            |c: &Contract| c.outstanding > 0 && matches!(c.status, ContractStatus::Active | ContractStatus::Expired);
        let mut out = BTreeMap::new();
        for m in holders {
            #[cfg(test)]
            if counted {
                LIFTED_VISITS.with(|c| c.set(c.get() + 1));
            }
            for &(leg, piece) in &m.legs {
                let Some(p) = self.contracts.get(&piece).filter(|c| live(c)) else { continue };
                let held = p.held.amount();
                let owed = self.contracts.get(&leg).filter(|c| live(c)).map_or(0, |c| c.outstanding);
                let lift = held - owed.min(held);
                if lift == 0 {
                    continue;
                }
                let amounts: Vec<u64> = p.held.seed.iter().map(|&(_, a)| a).collect();
                let shares = crate::loss::allocate(&amounts, lift, held);
                let lifted: Vec<(usize, u64)> = p
                    .held
                    .seed
                    .iter()
                    .zip(shares)
                    .filter(|&(_, s)| s > 0)
                    .map(|(&(u, _), s)| (u, s))
                    .collect();
                out.insert(piece, lifted);
            }
        }
        out
    }

    /// **`lifted`, summed per debtor**: of each defaulter's pieces, the hold
    /// the seed no longer stands behind once the leg is paid, in minor units.
    /// The hold stays, so the defaulter's standing stays consumed, and what it
    /// holds is the defaulter's debt to the member that stood behind it, which
    /// covered credit (`covered_minor`) and backing (`carried_minor`) leave out.
    pub fn lifted_by_debtor(&self) -> BTreeMap<MemberId, u64> {
        let mut out: BTreeMap<MemberId, u64> = BTreeMap::new();
        for (piece, shares) in self.lifted() {
            let Some(c) = self.contracts.get(&piece) else { continue };
            let lift = shares.iter().fold(0u64, |s, &(_, a)| s.saturating_add(a));
            let e = out.entry(c.debtor).or_insert(0);
            *e = e.saturating_add(lift);
        }
        out
    }

    /// `lifted`, summed per seed arc.
    pub(crate) fn lifted_by_seed(&self) -> BTreeMap<usize, u64> {
        let mut out: BTreeMap<usize, u64> = BTreeMap::new();
        for shares in self.lifted().into_values() {
            for (u, s) in shares {
                let e = out.entry(u).or_insert(0);
                *e = e.saturating_add(s);
            }
        }
        out
    }

    /// What `m`'s legs and the pieces they answer count twice: per pair, the
    /// smaller of the leg's outstanding debt and the flow the piece still
    /// holds on `id`'s seed arc, each read only while live. Never more than
    /// `debt_out`, since every leg is a distinct live row of `id`'s own
    /// (`invariants`, the member row).
    pub(crate) fn leg_overlap(&self, id: MemberId, m: &Member) -> u64 {
        let live =
            |c: &Contract| c.outstanding > 0 && matches!(c.status, ContractStatus::Active | ContractStatus::Expired);
        m.legs
            .iter()
            .map(|&(leg, piece)| {
                let owed = self.contracts.get(&leg).filter(|c| live(c)).map_or(0, |c| c.outstanding);
                let held: u64 = self
                    .contracts
                    .get(&piece)
                    .filter(|c| live(c))
                    .map_or(0, |c| c.held.seed.iter().filter(|&&(u, _)| u == id as usize).map(|&(_, f)| f).sum());
                owed.min(held)
            })
            .fold(0u64, u64::saturating_add)
    }

    /// Whether `id` has declared a seed: whose own covered debt is a fixed
    /// hold, since a reroute of the pool could feed it from its own seed arc
    /// (`flow::may_reroute`'s reason).
    pub fn is_seed_member(&self, id: MemberId) -> bool {
        self.seed_members.contains_key(&id)
    }

    /// **The term epoch `e` falls in**, counted from epoch 0 in the chain's
    /// terms (`min_maturity_epochs`, genesis data): the key a member's sales
    /// tally is kept under (`Member.sold`).
    pub fn term_of(&self, e: u64) -> u64 {
        e / self.params.min_maturity_epochs.max(1)
    }

    /// **Whether the term before this one is one the chain ran whole**: it
    /// began at or after the epoch the chain started running at
    /// (`started_epoch`). Until then there is no last term to show a sales
    /// figure for, and a community in its first terms is told nothing it
    /// cannot yet have.
    pub fn last_term_ran(&self) -> bool {
        let term = self.term_of(self.epoch);
        self.started_epoch > 0
            && term > 0
            && (term - 1).saturating_mul(self.params.min_maturity_epochs) >= self.started_epoch
    }

    /// Utilisation, the covered credit the seed stands behind over `Σ seed`
    /// (`covered_minor`: the drawn flow less what paid legs have lifted) — one
    /// of the three figures §Adoption says a seed member needs in order to
    /// revise a declaration. Pinned at 1.0 means every seed arc is drawn to its
    /// declaration, so the ceiling is binding and credit is being rationed
    /// first-come-first-served; a lifted hold is room the seed has back for new
    /// cover, and reading it as drawn read a ceiling as binding that was not.
    /// Never above 1.0 (invariant 5). A reading for the views alone, as
    /// `covered_minor` is.
    pub fn utilisation(&self) -> f64 {
        let seed: u64 = self.seed_members.values().sum();
        if seed == 0 {
            return 0.0;
        }
        self.covered_minor() as f64 / seed as f64
    }
}
