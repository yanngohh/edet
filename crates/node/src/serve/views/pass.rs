//! The pass read's view: who may be issued a pass, and what it states
//! (`crate::pass`).

use edet_state::count::Figures;
use edet_state::types::MemberStatus;

use crate::pass::Pass;

/// **Why a pass is not issued.** Each is answered to the member alone, who
/// signed the read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassRefusal {
    /// The credential is not the member's own, or there is none: a pass is
    /// read by the member it is about, billed to it, and sealed to it.
    NotOwn,
    /// The member is suspended or has left.
    NotActive,
    /// The member asked to leave (`Member.exit_at`): no pass is issued while
    /// the exit waits, so the wait outlasts every pass it was issued.
    ExitPending,
    /// The ledger found the row empty (`Member.empty_since`): no pass is
    /// issued while the row waits to be retired, so the wait outlasts every
    /// pass it was issued. A trade naming the row ends the wait at the next
    /// epoch boundary.
    Empty,
    /// A guardian rotation waits on the member (`Member.pending_rotation`):
    /// no pass is issued until it is finalized or vetoed, so a pass names
    /// the keys the account signed with up to the epoch the rotation was
    /// asked for in, and the ledger takes a purchase made under it with them
    /// (`Member::signs_under_pass`).
    RotationPending,
    /// A row whose keys a pass cannot name: none, or more than
    /// `pass::MAX_PASS_KEYS`.
    Keys,
}

impl PassRefusal {
    /// The sentence a refusal is answered with.
    pub fn say(self) -> &'static str {
        match self {
            PassRefusal::NotOwn => "forbidden: a pass is read by its own member",
            PassRefusal::NotActive => "no pass: the member is not active",
            PassRefusal::ExitPending => "no pass: the member asked to leave",
            PassRefusal::Empty => "no pass: the row is empty and waits to be retired",
            PassRefusal::RotationPending => "no pass: a key rotation is pending",
            PassRefusal::Keys => "no pass: the row's keys cannot be named",
        }
    }
}

/// **A pass with its ceiling still owed**: everything the ledger copy says,
/// read with no cut, and the cut left to `finish`, which the HTTP handler
/// runs under a permit where it is not cached.
#[derive(Clone, Debug)]
pub struct PassDraft {
    pub member: u64,
    chain_id: String,
    keys: Vec<edet_state::types::Key>,
    read_epoch: u64,
    good_until: u64,
    figures: Figures,
}

/// **The pass `viewer` may be issued about `id` on `st`**, or why none is:
/// the member's own read, of a member that is active with no exit pending,
/// no rotation pending and a row the ledger has not found empty. The figures
/// are read here; the ceiling waits for the cut.
pub fn pass_draft(st: &edet_state::State, id: u64, viewer: Option<u64>) -> Result<PassDraft, PassRefusal> {
    if viewer != Some(id) {
        return Err(PassRefusal::NotOwn);
    }
    let m = st.members.get(&id).ok_or(PassRefusal::NotOwn)?;
    if m.status != MemberStatus::Active || m.corridor.is_some() {
        return Err(PassRefusal::NotActive);
    }
    if m.exit_at.is_some() {
        return Err(PassRefusal::ExitPending);
    }
    if m.empty_since.is_some() {
        return Err(PassRefusal::Empty);
    }
    if m.pending_rotation.is_some() {
        return Err(PassRefusal::RotationPending);
    }
    if m.keys.is_empty() || m.keys.len() > crate::pass::MAX_PASS_KEYS {
        return Err(PassRefusal::Keys);
    }
    let mut keys = m.keys.clone();
    keys.sort_unstable();
    keys.dedup();
    Ok(PassDraft {
        member: id,
        chain_id: st.chain_id.clone(),
        keys,
        read_epoch: st.epoch,
        good_until: st.epoch.saturating_add(st.params.pass_life_epochs()),
        figures: Figures::of(st, &m.count),
    })
}

impl PassDraft {
    /// The pass, its ceiling read off `capacity`, the raw cut into the member
    /// in minor units.
    pub fn finish(self, capacity: u64) -> Pass {
        Pass {
            chain_id: self.chain_id,
            member: self.member,
            keys: self.keys,
            read_epoch: self.read_epoch,
            good_until: self.good_until,
            top: self.figures.top,
            ceiling: self.figures.ceiling(capacity),
        }
    }
}
