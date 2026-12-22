//! What an agent is: a behaviour, a consent rule, and the probe it exists for.

use std::cell::RefCell;
use std::collections::BTreeMap;

use edet_kernel::constants as k;
use edet_state::state::State;
use edet_state::types::*;

use crate::intent::{Ask, Intent};
use crate::population::World;
use crate::rng::Rng;

/// What one archetype exists to reach, and whether it reached it.
///
/// An archetype that never emits the transition it exists to test is scenery,
/// so this is part of every run's summary rather than a thing a test asks for.
#[derive(Clone, Debug)]
pub struct Probe {
    /// The transition it exists to reach and the property it asserts.
    pub what: &'static str,
    pub reached: bool,
    pub detail: String,
}

impl Probe {
    pub fn new(what: &'static str) -> Self {
        Probe { what, reached: false, detail: String::new() }
    }
}

/// A behaving agent.
pub trait Strategy {
    fn name(&self) -> &'static str;

    /// What this agent does this tick, in order. At most
    /// [`crate::intent::MAX_INTENTS_PER_TICK`].
    fn act(&mut self, view: &AgentView, rng: &mut Rng) -> Vec<Intent>;

    /// Would this agent sign, in `ask.role`, the intent another agent
    /// emitted?
    ///
    /// The default is the one a population needs to be honest about: no. A
    /// strategy that wants to trade says so.
    fn consents(&mut self, _view: &AgentView, _ask: &Ask, _rng: &mut Rng) -> bool {
        false
    }

    /// Called once at the end of every tick, and once more at the end of the
    /// run, with everything this agent emitted. Where a probe that is about a
    /// SEQUENCE — a row that expired through the sweep, a bound that must not
    /// grow with the tick — accumulates its evidence.
    fn observe(&mut self, _view: &AgentView, _log: &[crate::intent::AgentLog]) {}

    fn probe(&self) -> Probe;

    /// Counts behind the probe that a command sums over every agent of the
    /// archetype (`run::Ended::tallies`), where the report's line names one.
    /// None by default.
    fn tallies(&self) -> Vec<(&'static str, u64)> {
        Vec::new()
    }
}

/// What the ledger read at the FIRST ask in a tick, shared by every agent for
/// the rest of it.
///
/// The capacity distribution costs one cut per member and a strategy reads a
/// capacity several times a tick, so a population of `n` would otherwise cost
/// `n²` cuts a tick — which is the whole run.
///
/// **The price is staleness inside the tick, and it is not zero.** Every
/// transition applied later in the same tick moves capacity, and the cache
/// does not follow it: an agent acting late in a tick reads a member as the
/// first reader of that tick found them, which is a wallet that has not
/// refreshed since — and not even one consistent instant, since each member is
/// cached at whichever ask came first. It changes what an agent DECIDES and
/// never what the ledger ADMITS: every envelope is applied to the live state
/// and judged by the audit there.
#[derive(Default)]
pub struct TickCache {
    capacity: RefCell<BTreeMap<MemberId, u64>>,
    capacity_raw: RefCell<BTreeMap<MemberId, u64>>,
    backing: RefCell<BTreeMap<MemberId, u64>>,
    conferrable: RefCell<BTreeMap<MemberId, u64>>,
    seed_reach: RefCell<BTreeMap<MemberId, u64>>,
    active: RefCell<Option<Vec<MemberId>>>,
    /// The contract book indexed three ways, built in ONE pass the first time
    /// any agent asks. Without it every agent walks every row every tick, so
    /// a population of `n` over a book of `r` costs `n x r` a tick. The same
    /// staleness as above: a row booked after the index was built is not in
    /// it until the next tick, while a listed row's status and amounts are
    /// read live off the book.
    rows: RefCell<Option<Rows>>,
}

/// The contract book, indexed by the three questions a strategy asks of it.
#[derive(Default)]
struct Rows {
    by_debtor: BTreeMap<MemberId, Vec<ContractId>>,
    by_creditor: BTreeMap<MemberId, Vec<ContractId>>,
    panels: BTreeMap<MemberId, Vec<ContractId>>,
}

impl TickCache {
    /// A tick is one epoch, and an epoch decays every stake, so nothing here
    /// survives one.
    pub fn clear(&mut self) {
        self.capacity.borrow_mut().clear();
        self.capacity_raw.borrow_mut().clear();
        self.backing.borrow_mut().clear();
        self.conferrable.borrow_mut().clear();
        self.seed_reach.borrow_mut().clear();
        *self.active.borrow_mut() = None;
        *self.rows.borrow_mut() = None;
    }
}

/// The ledger as one agent reads it this tick.
pub struct AgentView<'a> {
    pub st: &'a State,
    pub world: &'a World,
    pub cache: &'a TickCache,
    /// The seat this agent acts from.
    pub me: MemberId,
    /// The agent's own index, which is what "controlled by me" is about.
    pub agent: usize,
    pub tick: u64,
}

impl AgentView<'_> {
    pub fn epoch(&self) -> u64 {
        self.st.epoch
    }

    /// Does this agent control that member — its own seat, or a row it
    /// seated? A member it controls is never asked for consent.
    pub fn controls(&self, id: MemberId) -> bool {
        self.world.agent_of(id) == self.agent
    }

    /// The members this agent controls, in ascending id.
    pub fn seats(&self) -> &[MemberId] {
        self.world.seats_of(self.agent)
    }

    pub fn capacity_minor(&self, id: MemberId) -> u64 {
        if let Some(&v) = self.cache.capacity.borrow().get(&id) {
            return v;
        }
        let v = self.st.capacity_of_minor(id);
        self.cache.capacity.borrow_mut().insert(id, v);
        v
    }

    /// The residual cut with no status gate (`State::capacity_raw_minor`):
    /// what `capacity_minor` reads before suspension or exit zeroes it. Not
    /// the pristine cut — that is `State::gross_capacity_of_set_minor`, with
    /// nothing outstanding, and what a bound over a set is stated against.
    pub fn capacity_raw_minor(&self, id: MemberId) -> u64 {
        if let Some(&v) = self.cache.capacity_raw.borrow().get(&id) {
            return v;
        }
        let v = self.st.capacity_raw_minor(id);
        self.cache.capacity_raw.borrow_mut().insert(id, v);
        v
    }

    /// **What the community stands behind this member altogether**
    /// (`State::backing_minor`): the capacity they can still draw plus the
    /// covered credit they carry that the seed still stands behind. The
    /// advisory score reads this and never the residual capacity, which has
    /// the member's own covered debt taken off already — scored against it,
    /// that debt counts twice.
    ///
    /// Composed from the cached capacity rather than by calling
    /// `State::backing_minor`, which would run the member's cut a second time
    /// this tick; the carried half is that function's own
    /// (`State::carried_minor`), read live at the first ask. On a fresh cache
    /// the two are equal, and the test below holds them so.
    pub fn backing_minor(&self, id: MemberId) -> u64 {
        if let Some(&v) = self.cache.backing.borrow().get(&id) {
            return v;
        }
        let v = self.capacity_minor(id).saturating_add(self.st.carried_minor(id));
        self.cache.backing.borrow_mut().insert(id, v);
        v
    }

    pub fn conferrable_minor(&self, id: MemberId) -> u64 {
        if let Some(&v) = self.cache.conferrable.borrow().get(&id) {
            return v;
        }
        let v = self.st.conferrable_minor(id);
        self.cache.conferrable.borrow_mut().insert(id, v);
        v
    }

    pub fn seed_reach_minor(&self, id: MemberId) -> u64 {
        if let Some(&v) = self.cache.seed_reach.borrow().get(&id) {
            return v;
        }
        let v = self.st.seed_reach_minor(id);
        self.cache.seed_reach.borrow_mut().insert(id, v);
        v
    }

    /// Every Active member, in ascending id.
    pub fn active(&self) -> Vec<MemberId> {
        if let Some(v) = self.cache.active.borrow().as_ref() {
            return v.clone();
        }
        let v: Vec<MemberId> = self
            .st
            .members
            .values()
            .filter(|m| m.status == MemberStatus::Active)
            .map(|m| m.id)
            .collect();
        *self.cache.active.borrow_mut() = Some(v.clone());
        v
    }

    /// Active members this agent does not control — who there is to trade
    /// with.
    pub fn counterparties(&self) -> Vec<MemberId> {
        self.active().into_iter().filter(|&id| !self.controls(id)).collect()
    }

    /// **The advisory score the wallet's acceptance rule reads**, over the
    /// figures a view serves, fed the member's BACKING as the kernel states it
    /// (`edet_kernel::risk::member_risk`).
    ///
    /// This is the kernel's implementation of the formula. The wallet carries
    /// its own, in TypeScript (`ui/wallet/src/lib/risk.ts`), held to the
    /// kernel's fixtures by its tests: two implementations of one formula, and
    /// a figure here is about the client only while the two are fed the same
    /// inputs.
    pub fn risk(&self, id: MemberId) -> f64 {
        let Some(m) = self.st.members.get(&id) else { return 1.0 };
        edet_kernel::risk::member_risk(
            State::from_minor(self.backing_minor(id)),
            State::from_minor(m.debt_out),
            State::from_minor(m.rep.d_in_minor),
            State::from_minor(m.rep.d_out_minor),
            self.st.params.risk_k,
            self.st.params.v_base,
        )
    }

    /// Build the tick's row index if nobody has yet.
    fn rows(&self) {
        if self.cache.rows.borrow().is_some() {
            return;
        }
        let mut rows = Rows::default();
        for c in self.st.contracts.values() {
            if matches!(c.status, ContractStatus::Active | ContractStatus::Expired) {
                rows.by_debtor.entry(c.debtor).or_default().push(c.id);
                // A row naming its own debtor where a creditor would stand —
                // a leg, or a debt owed back to the levy — is nobody's claim.
                if c.creditor != c.debtor {
                    rows.by_creditor.entry(c.creditor).or_default().push(c.id);
                }
            }
            if let Some(t) = c.arb.as_ref() {
                if !c.arb_awarded {
                    for &a in &t.arbiters {
                        rows.panels.entry(a).or_default().push(c.id);
                    }
                }
            }
        }
        *self.cache.rows.borrow_mut() = Some(rows);
    }

    /// Live obligations owed by this member, oldest first.
    pub fn debts_of(&self, id: MemberId) -> Vec<ContractId> {
        self.rows();
        let rows = self.cache.rows.borrow();
        rows.as_ref().and_then(|r| r.by_debtor.get(&id)).cloned().unwrap_or_default()
    }

    /// Live claims held by this member, oldest first.
    pub fn claims_of(&self, id: MemberId) -> Vec<ContractId> {
        self.rows();
        let rows = self.cache.rows.borrow();
        rows.as_ref().and_then(|r| r.by_creditor.get(&id)).cloned().unwrap_or_default()
    }

    /// Rows whose consented panel names this member and whose award has not
    /// been minted — an arbiter's duty, which nobody can ask them to perform
    /// because the AMOUNT is their own judgement.
    pub fn panels_of(&self, id: MemberId) -> Vec<ContractId> {
        self.rows();
        let rows = self.cache.rows.borrow();
        rows.as_ref().and_then(|r| r.panels.get(&id)).cloned().unwrap_or_default()
    }

    /// Is this member's write budget open at all?
    pub fn established(&self, id: MemberId) -> bool {
        edet_state::bond::established(self.st, id)
    }

    pub fn bond_headroom_minor(&self, id: MemberId) -> u64 {
        self.st.bond_headroom_minor(id)
    }

    pub fn bond_unit_minor(&self) -> u64 {
        self.st.params.bond_unit_minor()
    }

    /// What one row holds of its sponsor's reach (`ParamKey::SeatFraction`),
    /// apart from the bond a write encumbers.
    pub fn seat_unit_minor(&self) -> u64 {
        self.st.seat_price_minor()
    }

    /// **What a member's standing still carries in NEW ROWS**, minor units,
    /// over `seat_unit_minor`.
    ///
    /// Served so an archetype can MEASURE the ceiling, never so it can decide
    /// against it: a farm that pre-filtered on this would be measuring its own
    /// strategy rather than the ledger's rule, which is why the farm goes on
    /// asking `bond_headroom_minor` and lets `ET-BND-006` be the signal.
    pub fn seat_reach_minor(&self, id: MemberId) -> u64 {
        self.st.seat_reach_minor(id)
    }

    /// The shortest settlement term any chain admits. No `ParamKey` reaches
    /// it, so a strategy that draws below it has drawn a refusal.
    pub fn min_term(&self) -> u64 {
        self.st.params.min_maturity_epochs.max(k::MIN_MATURITY_EPOCHS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::Audit;
    use crate::keys::member_key;
    use crate::population::Population;
    use edet_state::tx::Tx;

    /// **The view's backing is the ledger's**, member by member, on a book
    /// carrying covered credit — some of it outstanding, some of it in
    /// default, and then a leg paid, whose piece the seed no longer stands
    /// behind — and the score reads it rather than the residual.
    ///
    /// Mutation that bites: the view summing the covered parts on its own
    /// again; the defaulter reads what the paid leg lifted.
    #[test]
    fn the_views_backing_is_the_ledgers_and_the_score_reads_it() {
        let pop = Population::named("honest").expect("a named population");
        let (mut d, world, _) = pop.genesis(Audit::EveryTransition);
        // The creditor never spends what it is paid, so with the rule on its
        // negative debt would pay the leg the default writes: this scene
        // measures the view on a book whose leg stands, not the levy.
        d.st.params.lapse = false;
        let term = d.st.params.min_maturity_epochs;
        // Three genesis-backed members borrow half of what their cut carries,
        // covered, from a fourth; one of them never pays.
        let creditor: MemberId = 6;
        let mut rows = Vec::new();
        for debtor in [3u64, 4, 5] {
            let amount = State::from_minor(d.st.capacity_of_minor(debtor) / 2);
            rows.push(d.st.next_contract);
            d.ok(
                Tx::Sale {
                    seller: Party::Member(creditor),
                    buyer: Party::Member(debtor),
                    amount,
                    maturity_epochs: term,
                    arb: None,
                    offline: None,
                },
                &[member_key(creditor as usize), member_key(debtor as usize)],
            );
        }
        assert!(rows.iter().all(|c| d.st.contracts[c].covered), "the scene is about covered credit");
        let paid = d.st.contracts[&rows[0]].clone();
        d.ok(
            Tx::repayment(paid.debtor, creditor, State::from_minor(paid.outstanding)),
            &[member_key(paid.debtor as usize), member_key(creditor as usize)],
        );
        d.goto(d.st.epoch + term + 1);
        assert_eq!(d.st.contracts[&rows[1]].status, ContractStatus::Expired, "one row must be in default");

        let cache = TickCache::default();
        let view = AgentView { st: &d.st, world: &world, cache: &cache, me: 0, agent: 0, tick: 1 };
        for &id in d.st.members.keys() {
            assert_eq!(view.backing_minor(id), d.st.backing_minor(id), "member {id}");
        }
        // A member carrying covered credit: backing is above the residual, and
        // the score on backing is the kernel's score on the ledger's figure.
        let m = &d.st.members[&5];
        assert!(view.backing_minor(5) > view.capacity_minor(5), "the carried half must be read");
        let on_backing = edet_kernel::risk::member_risk(
            d.st.backing(5),
            State::from_minor(m.debt_out),
            State::from_minor(m.rep.d_in_minor),
            State::from_minor(m.rep.d_out_minor),
            d.st.params.risk_k,
            d.st.params.v_base,
        );
        assert_eq!(view.risk(5), on_backing);

        // A seed member that stood behind the default sells to the creditor,
        // whose balance pays it: its receipt pays its leg first, and the seed
        // stands behind that much less of the defaulter's piece.
        let defaulter = d.st.contracts[&rows[1]].debtor;
        let holder = d.st.members.values().find(|m| !m.legs.is_empty()).map(|m| m.id).expect("a leg");
        let (leg, _) = d.st.members[&holder].legs[0];
        let owed = d.st.contracts[&leg].outstanding;
        let was = d.st.backing_minor(defaulter);
        d.ok(
            Tx::Sale {
                seller: Party::Member(holder),
                buyer: Party::Member(creditor),
                amount: State::from_minor(owed),
                maturity_epochs: term,
                arb: None,
                offline: None,
            },
            &[member_key(holder as usize), member_key(creditor as usize)],
        );
        let lifted = d.st.lifted_by_debtor().get(&defaulter).copied().unwrap_or(0);
        assert!(lifted > 0, "the paid leg lifts the piece");
        assert_eq!(d.st.backing_minor(defaulter), was - lifted, "and the defaulter's backing falls by it");
        let cache = TickCache::default();
        let view = AgentView { st: &d.st, world: &world, cache: &cache, me: 0, agent: 0, tick: 1 };
        for &id in d.st.members.keys() {
            assert_eq!(view.backing_minor(id), d.st.backing_minor(id), "member {id}, the leg paid");
        }
    }
}
