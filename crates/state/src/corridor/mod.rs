//! **Corridors: what crosses between two ledgers is a member.**
//!
//! A corridor to partner chain `P` is one ordinary row on this ledger
//! (`Member.corridor`), levied as any holder and earning capacity as any
//! member does, by its debts being paid down by payers who stake it. It holds
//! no key, no seed, no guardian and no consensus key, so nobody signs for it:
//! its authority is the certificate of the block that commits what it does.
//! Nothing outside this ledger's own total order authorises a transition
//! inside it, and no quantity from another order enters the cut. What the
//! state machine learns about the partner is WHOSE SIGNATURES COUNT as
//! evidence, a validator set the opening vote wrote and a `CorridorSetUpdate`
//! advances, so verifying evidence is a pure rule every replica computes
//! alike. **That set has a trusting period**: it counts for
//! `k::CORRIDOR_TRUST_EPOCHS` epochs from the epoch it was recorded or last
//! read again (`Corridor.recorded_epoch`), and past them a mirror, a forward,
//! a refusal, a settlement and a unit update refuse whatever the keys attested
//! (`ET-COR-017`, `trust_lapsed`), so keys a partner rotated away from or lost
//! stop counting once nobody has read the set again. Reading it again is the
//! set update: the same set at a higher partner height renews the period, a
//! changed set is followed where the recorded validators who attested it hold
//! more than a third of its power, and a set that outran the record is
//! followed by the two-thirds repointing.
//!
//! **A payment from a on ledger A to b on ledger B**, in order:
//!
//! 1. `CorridorSend` on A: a buys from A's corridor row, naming b's key, the
//!    amount and the ROUTE, the chains the payment goes on to past B (empty
//!    for b a member of B). Funded only (`sale::Mode::Send`): netting, a's
//!    balance and a's cover, the rest refused, never an IOU the row holds.
//!    Numbered in A's order; **the record is the purchase's own contract
//!    row** (`Contract.send`, `SendRecord`), the corridor holding only the
//!    index of what is in flight (`Corridor.in_flight`, `waiting`).
//! 2. `CorridorMirror` on B, on the evidence of more than a third of A's
//!    power that send `n` was made, a PAGE of A's line attested as served
//!    (`SendsPage`, `sends_page_path`) that names it: B's corridor row buys
//!    the amount at the corridor's rate from b (`sale::Mode::Mirror`,
//!    `priced`), b consenting by signing. **Each number once, in any order
//!    inside the window** `[next_mirror, next_mirror + k::CORRIDOR_WINDOW)`
//!    (`unhandled`), the watermark moving past the prefix handled whole
//!    (`advance`), the records below it kept as RUNS (`Corridor.mirrored`).
//!    Or, where the route goes on, `CorridorForward` on B (below). Or, where
//!    neither can apply and the wait is over, `CorridorRefuse`, a page at a
//!    time: each number is marked refused (`Corridor.refused`) until the
//!    watermark passes it, and no record outlives that. A send A marked lost
//!    (`sweep_lost`, the close) is refused at once: its sender has given it
//!    up, so no signature could make it a mirror.
//! 3. `CorridorSettle` on A, on the evidence of how B handled a page of its
//!    numbers (`MirrorsPage`): mirrored closes a send, refused refunds it, A's
//!    row paying a back (`sale::Mode::Refund`), staking nobody. A send nobody
//!    settles within a `k::CLOSED_RETENTION_EPOCHS` of calendar days is lost
//!    (`sweep_lost`): the row keeps what it was paid, so a partner gone
//!    silent costs the sender and never the partner, and B keeps the record
//!    of a mirror twice that long (`prune`).
//!
//! **A payment routed on (a on A pays c on C through B).** The send names the
//! route `[C]`. B's validators read it as any send and, since the route goes
//! on, submit `CorridorForward` (`forward`): B's row for A, the inbound row,
//! buys from B's row for C, the outbound row, A's amount at B's rate for A
//! (`sale::Mode::Forward`: funded only, nobody signs, nobody is staked), and
//! B records a send of its own toward C, numbered in B's order, its sender
//! the inbound row, its route the rest, `forwarded_from` naming A's number.
//! A's number is handled at once (it holds no window place): it waits in
//! `Corridor.forwards` for the onward send's word, and B's settlement of
//! that send folds it as mirrored or refused (`resolve_forward`); an onward
//! send LOST folds as refused, since the inbound row is its sender and bears
//! a lost send as any sender does, and A then refunds a. C mirrors B's send
//! as any send. The outbound corridor's `forwarding` dial says whether B
//! carries anybody's payments on to C (`ET-COR-015`); the route must stand
//! at every hop (`route_holds`, `ET-COR-016`). The forward is priced like a
//! mirror, to the inbound row's budget (`bond::mirror_row`), so a partner's
//! members write on B at B's price.
//!
//! **The unit is a governed rate** (`Corridor.rate_ppb`): this ledger's minor
//! units per one of the partner's, times 10^9, one to one at the opening, a
//! step at a time by a vote at the ordinary bar (`ProposalKind::CorridorRate`).
//! Either side's re-denomination keeps it in real terms: ours multiplies it by
//! our factor (`State::rescale`), the partner's divides it by the partner's,
//! read off the unit it serves (`CorridorPartnerUnit`, `UNIT_PATH`).
//!
//! The mirror, the forward and the refund stake nobody because the payer, a
//! corridor row, signed nothing; the send stakes its seller, the row, as any
//! purchase does when the receipt pays the seller's debts down. **A mirror is
//! priced as a sale is**: its work bond is charged to the corridor row's
//! budget first and to the seller, the only signer, where the row cannot pay
//! it (`bond::due`), so the partner's members write here at this ledger's
//! price and not at theirs; a forward likewise, to the inbound row alone. A
//! refund and a refusal write nothing that lasts and are free.
//!
//! **Standing is reciprocity and nobody votes an amount**: the row's capacity
//! is what members have staked on it by paying its debts, so a corridor that
//! nobody imports through covers nothing and every mirror into it is the
//! seller's IOU. The network cut bound follows from Theorem cut applied per
//! ledger, since a corridor row is a plain account.
//!
//! **What a send may leave waiting is bounded where it is made**: a member
//! has at most `k::MAX_STALE_SENDS` sends in flight on a corridor that are
//! STALE, older than `k::STALE_SEND_DAYS` calendar days (the silent
//! beneficiaries, each holding a place in the partner's window for the
//! wait), and a corridor row forwarding for a partner at most
//! `k::MAX_STALE_FORWARDS` (`ET-COR-012`, `stale_waiting`); a fresh send is
//! bounded by its funding alone.

mod evidence;
mod sweep;
mod transitions;
mod votes;
mod window;
mod wire;

use edet_kernel::constants as k;

use crate::errors::*;
use crate::state::State;
use crate::types::*;

pub use evidence::{
    height_min, screen_crank, screen_evidence, screen_mirror, signatures_hold, verify_evidence, verify_evidence_at,
    vouched_by_attesters,
};
pub use sweep::{lost_day, stale_waiting};
pub(crate) use sweep::{named_contracts, named_members, prune, refuse_row, sweep_closed, sweep_lost};
pub use transitions::{cannot_forward, cannot_mirror, refusal_due};
pub(crate) use transitions::{
    forward, mirror, partner_unit, refuse, send, set_update, settle, vet_forward, vet_mirror,
};
pub(crate) use votes::{check_kind, enact_close, enact_forwards, enact_open, enact_rate, enact_repoint};
pub use window::{
    entered_day, entered_day_of, handled_ahead, handling_of, in_window, is_past, mirrored_below, path_safe, priced,
    rate_step_holds, rerated, route_holds, unhandled, unhandled_numbers, unit_step_holds, MAX_RATE_PPB, RATE_ONE_PPB,
};
pub use wire::{
    covering_page_path, mirrors_page_path, mirrors_page_path_of, page_path_of, parse_mirrors_page_path,
    parse_sends_page_path, sends_page_path, ForwardedFrom, MirrorRow, MirrorsPage, SendRow, SendsPage, UnitBody,
    WireMirrorStatus, WireSendStatus, UNIT_PATH, VALIDATORS_PATH,
};
pub(crate) use wire::{OnPartner, SentOnPartner};

/// The longest chain id a corridor may name: the registry and the proposals
/// that open it hold it for as long as they live.
pub const MAX_CHAIN_ID_LEN: usize = 256;

/// The most validators a recorded partner set may hold: a stock every block
/// hashes, and a set update may carry no more attestations than it has. 96 is
/// what a two-thirds update fits under `MAX_TX_BYTES` with: 64 attestations of
/// 96 bytes (a key and a signature) and a body of 96 validator lines of about
/// 90 bytes each. A larger partner cannot be followed by a set update and is
/// refused at the vote (`ET-COR-008`), not discovered when it first moves.
pub const MAX_PARTNER_SET: usize = 96;

// --------------------------------------------------------------- evidence --

/// The evidence a transition acts on: which share of the recorded set's power
/// must have attested it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quorum {
    /// More than a third, the safety assumption of the partner's own chain:
    /// fewer than a third byzantine means a group above a third holds an
    /// honest validator. For a send, a mirror and a refusal.
    Third,
    /// More than two thirds, for a new validator set and for a new unit: the
    /// set is what every later piece of evidence is counted against, and the
    /// unit reprices every mirror after it.
    TwoThirds,
}

impl Quorum {
    /// Whether `power` of a set holding `total` is above this quorum's share of
    /// it: strictly more than a third, or strictly more than two thirds.
    pub fn clears(self, power: u128, total: u128) -> bool {
        match self {
            Quorum::Third => power * 3 > total,
            Quorum::TwoThirds => power * 3 > total * 2,
        }
    }
}

fn open_corridor<'a>(state: &'a State, partner: &str) -> Res<&'a Corridor> {
    match state.corridors.get(partner) {
        Some(c) if c.status == CorridorStatus::Open => Ok(c),
        _ => Err(Error(ET_COR_NOT_OPEN)),
    }
}

/// **Whether a set recorded at `recorded_epoch` has outlived its trusting
/// period** at `epoch`: more than `k::CORRIDOR_TRUST_EPOCHS` epochs old.
pub fn trust_lapsed(epoch: u64, recorded_epoch: u64) -> bool {
    epoch > recorded_epoch.saturating_add(k::CORRIDOR_TRUST_EPOCHS)
}

/// **Whether a set recorded at `recorded_epoch` is due to be read again** at
/// `epoch`: older than half its trusting period, the age at which a node's
/// corridor service submits the same set at a higher partner height, so the
/// record is renewed with half the period still ahead of it.
pub fn confirm_due(epoch: u64, recorded_epoch: u64) -> bool {
    epoch > recorded_epoch.saturating_add(k::CORRIDOR_TRUST_EPOCHS / 2)
}

/// **The corridor's recorded set, within its trusting period**, or
/// `ET-COR-017`: what a mirror, a forward, a refusal, a settlement and a unit
/// update read their evidence against. Asked before the evidence is, so a
/// record nobody has read again costs no signature check.
fn in_trust(state: &State, corridor: &Corridor) -> Res<()> {
    if trust_lapsed(state.epoch, corridor.recorded_epoch) {
        return Err(Error(ET_COR_STALE_SET));
    }
    Ok(())
}

/// `open_corridor`, and the set it records within its trusting period.
fn trusted_corridor<'a>(state: &'a State, partner: &str) -> Res<&'a Corridor> {
    let corridor = open_corridor(state, partner)?;
    in_trust(state, corridor)?;
    Ok(corridor)
}

// ----------------------------------------------------------- the records --

/// **The record of a send in flight**, by its corridor row and number: the
/// contract row the index names (`Corridor.in_flight`) and what it says.
pub fn send_record<'a>(state: &'a State, partner: &str, n: u64) -> Option<(ContractId, &'a SendRecord)> {
    let id = *state.corridors.get(partner)?.in_flight.get(&n)?;
    state.contracts.get(&id).and_then(|c| c.send.as_ref().map(|s| (id, s)))
}
