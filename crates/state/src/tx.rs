//! The transaction alphabet.
//!
//! Note what is absent: there is no admission, and there is no
//! creation either. An account is created by its first TRADE — a `Party::Key`
//! in a `Sale` — and needs no approval because creation grants nothing: an
//! account with no incident stakes has a capacity of zero.
//!
//! That is not a smaller claim than "created by its first signature", it is the
//! same one with the free channel closed. Creation had to be unbillable, and an
//! unbillable transition is bounded by nothing, so it carried a ledger-wide
//! per-epoch cap that shut onboarding for everybody the moment anyone filled it.
//! Folding creation into a bonded transition keeps it unapprovable — nobody
//! decides whether the row appears — while making it cost what every other row
//! costs.

use crate::types::*;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum Tx {
    // ---------------------------------------------------------- key custody
    /// Register the guardian set that may recover this account's keys.
    RegisterGuardians {
        member: MemberId,
        guardians: Vec<MemberId>,
        threshold: u32,
        veto_window_epochs: u64,
    },
    RotateRequest {
        member: MemberId,
        new_keys: Vec<Key>,
    },
    RotateVeto {
        member: MemberId,
    },
    RotateFinalize {
        member: MemberId,
    },
    /// Register or rotate the key this member's VALIDATOR signs consensus
    /// with — never one of `keys`, and never able to sign a transaction.
    ///
    /// Two keys because they live in different places and fail differently: a
    /// consensus key sits unencrypted on a server that answers the internet
    /// and signs a vote every second, a member key signs obligations from a
    /// device its holder carries. One key for both roles makes a validator host
    /// compromise an economic identity compromise, and leaves no rotation that
    /// does not also move the negative debt.
    ///
    /// **`proof` is the key's own signature** over the chain id and this
    /// member's address (`possession::consensus_key_message`), so a key is
    /// registered only by the party that holds it: a key published before it
    /// is registered cannot be parked by somebody else. It is zeros beside
    /// `key: None`, which has no key to prove. The last field of the variant,
    /// so no other variant moves in the consensus encoding.
    ///
    /// `key: None` retires the registration, which is how an operator stands
    /// their validator down. It is refused while they still hold voting
    /// power: a validator whose key the ledger cannot resolve is a validator
    /// no certificate can be verified against, and the set has to be able to
    /// name one for every member in it.
    SetConsensusKey {
        member: MemberId,
        key: Option<Key>,
        #[serde(with = "crate::types::sig64")]
        proof: [u8; 64],
    },
    /// **Voluntary exit, in two acts** (`apply::exit`): the first asks to
    /// leave and records when the exit falls due (`Member.exit_at`); the
    /// second, at or past it, leaves once every obligation and bond is
    /// cleared. One variant for both, so the wire keeps its shape: what an
    /// `Exit` does is read off whether an exit is pending.
    Exit {
        member: MemberId,
    },

    // ---------------------------------------------------------------- support
    /// Replace the supporter's listing: each beneficiary with the share, a
    /// fraction, of what the supporter's sales bring in that goes to them once
    /// the supporter's own near debts are served. The shares sum to at most one.
    ListBeneficiaries {
        supporter: MemberId,
        entries: Vec<(MemberId, f64)>,
    },
    /// **A purchase: the one trade.** The buyer pays the seller `amount`: first
    /// by netting what the seller owes the buyer by IOU, then from the buyer's
    /// positive balance (newest negative debt first), then by cover as far as the
    /// community covers the buyer (the buyer's debt to the community grows,
    /// falling due in `maturity_epochs`), and past that by an IOU the seller holds
    /// on the buyer, due on the same date. What the seller receives pays down
    /// what the seller owes, earliest due first — to anybody — and the rest is
    /// its balance.
    ///
    /// Either side may be named by key, which is how a newcomer's first trade
    /// creates their account (see `Party`). A party named by key must sign, and
    /// both sides already had to.
    ///
    /// **A creditor never has to buy from its debtor to be repaid.** Whoever the
    /// debtor sells to pays the debt: its covered part to the community, its
    /// IOU part to the creditor, automatically.
    ///
    /// **A sale that only nets is a repayment**, and the ledger says which
    /// (`sale::repays`); nobody marks it. It books nothing and moves no
    /// balance, so the term it names reaches nobody; it is FREE, because the
    /// discharge path must stay open to two parties with no allowance between
    /// them. The buyer, its creditor, signs it by its own key: guardians rotate
    /// a lost key first and sign no repayment (`sale::repay`).
    ///
    /// Consented arbitration terms, when present, are pinned on the row this
    /// purchase writes, immutable after: the buyer's remedy for non-delivery.
    ///
    /// **A purchase made with no node answering carries its offline terms**
    /// (`offline`, `OfflineTerms`): the epoch of the pass its seller read and
    /// the stretch of the buyer's count it claims. Inside its cover window it
    /// draws cover in the order of its buyer's count: none past the
    /// stretch's length, and none of what the buyer's earlier offline
    /// promises, not yet ordered, may still need; past it, it is booked as an
    /// IOU with no cover (`sale::count`). `None`, the purchase made with a
    /// node answering, draws cover as any purchase does. Appended after
    /// `arb`, so the encoding of every field before it is unchanged.
    Sale {
        seller: Party,
        buyer: Party,
        amount: f64,
        maturity_epochs: u64,
        arb: Option<ArbTermsWire>,
        offline: Option<OfflineTerms>,
    },

    // ------------------------------------------------------- seed members
    /// Lower or leave the seed member role.
    ///
    /// **This transition cannot RAISE a declaration, at any capacity.** A
    /// seed is a promise from outside the community, and no quantity the
    /// community computed about itself can stand in for one: capping a raise
    /// by the declarer's own capacity reads correctly one party at a time and
    /// is hollow cover in aggregate — twelve joiners wash-backing each
    /// other behind a seed of 100 declare 204,900 between them and borrow
    /// 204,800 of ledger-labelled COVERED credit. A seed rises through a
    /// ceremony and through nothing else: genesis, or a `SeedAmendment`
    /// (§Governance). Restating an unchanged seed is still legal, since
    /// `want == current` is not a raise.
    ///
    /// LOWERING is floored by the flow already committed through them
    /// (§Stability), because a withdrawal is decay applied to a source arc and
    /// takes the same floor: the debt did not shrink because the seed member
    /// changed their mind.
    ///
    /// `seed: 0` from a seed member carrying nothing leaves the role.
    DeclareSeed {
        member: MemberId,
        /// The new declared seed, in denomination units.
        seed: f64,
    },

    // -------------------------------------------------------------- contracts
    /// Move an IOU's date later, signed by its holder and its debtor. A debt
    /// owed to the community has nobody to consent for it and is never
    /// extended: past its date it is a default the seed members step in for.
    Extend {
        contract: ContractId,
        new_maturity_epoch: u64,
    },
    /// Permissionless default crank. The epoch sweep marks every default at the
    /// boundary it falls due in, so a submitted one finds the row already
    /// Expired and is refused; the variant stays because the alphabet is
    /// appended to.
    MarkExpired {
        contract: ContractId,
    },
    /// A panel arbiter's attestation of the disputed amount. The award is the
    /// median of every attestation the window receives, minted by the epoch
    /// sweep when the window closes and only if the quorum was reached,
    /// bounded by the ceiling and the original amount (`apply::arb_award`).
    ArbAttest {
        contract: ContractId,
        arbiter: MemberId,
        amount: f64,
    },

    // ------------------------------------------------------------- governance
    Propose {
        author: MemberId,
        kind: ProposalKind,
    },
    Assent {
        member: MemberId,
        proposal: ProposalId,
    },

    /// Permissionless forfeiture crank for a member in sustained exhaustion.
    /// The epoch sweep forfeits at the boundary that completes the exhaustion,
    /// so a submitted one finds nothing left to take and is refused, unless the
    /// member held no more than dust then and has placed a bond since; the
    /// variant stays because the alphabet is appended to.
    ///
    /// Deliberately shaped like `MarkExpired` rather than like a governance
    /// vote: validity is a pure state check (the target's saturated-epoch
    /// counter has reached the threshold), so the sanction can neither be
    /// forged against a member who never exhausted its bonds nor suppressed by
    /// whoever would have had to call the vote. A discretionary forfeiture
    /// would also hand its caller a choice about *when* the abuser's debt
    /// lands, and the design's whole claim is that nobody chooses.
    ForfeitBonds {
        member: MemberId,
    },

    /// Take back a proposal the author opened and the community has not
    /// enacted: it leaves the ledger with the assents it had gathered.
    ///
    /// **Only the author, and only while it is open.** An enacted proposal is
    /// a record of what the ceremony did, and a proposal is the author's
    /// own word: nobody else can take it back, and nothing here moves any
    /// state but the proposal. The second call refuses (the row is gone), which
    /// is what lets it be free like `Assent`; it is bounded by the proposals
    /// that were paid for. Appended last, so no earlier variant moves in the
    /// consensus encoding.
    Withdraw {
        author: MemberId,
        proposal: ProposalId,
    },

    // -------------------------------------------------------------- corridors
    /// **A payment across a corridor**, out of this ledger. The sender buys
    /// from the corridor row `partner` names, as a `Sale` buyer does, naming
    /// the key that is to be paid on the partner's ledger. Funded only: what
    /// the row owes the sender by IOU nets, then the sender's balance, then
    /// the cover its standing carries at the term named, and whatever remains
    /// is REFUSED (`ET-COR-002`), never an IOU the corridor holds, because the
    /// partner's claim on this ledger must rest on cover and not on a promise.
    /// Numbered in this ledger's order. Signed by the sender, bonded on it.
    /// Appended after `Withdraw`, so no earlier variant moves in the consensus
    /// encoding.
    CorridorSend {
        sender: MemberId,
        partner: String,
        beneficiary: Key,
        amount: f64,
        maturity_epochs: u64,
        /// **The chains the payment goes on to past the partner**, in order,
        /// empty for a payment to the partner's own member: each a hub that
        /// forwards it on its own corridor to the next (`CorridorForward`),
        /// the last the chain `beneficiary` is paid on. At most
        /// `k::MAX_ROUTE_HOPS`, all distinct, none this chain or the partner
        /// (`ET-COR-016`).
        route: Vec<String>,
    },
    /// **The partner's send number `n`, mirrored here** on the evidence of the
    /// partner's validators: the corridor row buys from the beneficiary the
    /// partner's amount at the corridor's rate (`Corridor.rate_ppb`, floored
    /// to a minor unit), at a term of at least this chain's, and the
    /// beneficiary consents by signing — an IOU the rule leaves is its own.
    /// `seller` names the beneficiary by member or by key (a key seats a
    /// newcomer on the corridor row's reach). **Priced like a `Sale`**: its
    /// work bond is charged to the corridor row's budget first (its allowance,
    /// then a bond on its headroom) and to the seller where the row cannot
    /// (`bond::mirror_row`). Any number of the window the ledger has not
    /// handled (`corridor::unhandled`), each number once; the evidence is a
    /// page of the partner's line that covers it (`corridor::SendsPage`).
    /// **`rate_ppb` is the rate the seller signed for**
    /// (`ET-COR-014` where it is not the corridor's rate in force): a rate vote
    /// enacted between the signature and the block would otherwise change what
    /// the seller is paid after it consented.
    CorridorMirror {
        partner: String,
        n: u64,
        evidence: Evidence,
        seller: Party,
        maturity_epochs: u64,
        rate_ppb: u64,
    },
    /// **The partner's sends on a page, refused here**: every number of the
    /// window not yet handled that the page (a page of the partner's line,
    /// the evidence that the sends were made) names and whose refusal is
    /// due — `k::CORRIDOR_WAIT_DAYS` calendar days past the later of the
    /// send's day and the day its number entered the window, or at once
    /// where the partner marked the send lost or the mirror (or the
    /// forward) provably cannot apply — each marked until the watermark
    /// passes it. A page naming nothing due is refused (`ET-COR-003`, or
    /// `ET-COR-006` where only waits stand in the way). Permissionless and
    /// free.
    CorridorRefuse {
        partner: String,
        evidence: Evidence,
    },
    /// **Our sends on a page, settled** on the evidence of how the partner
    /// handled them: a page of the partner's record of this chain's line
    /// (`corridor::MirrorsPage`), every send in flight it names mirrored
    /// closed, every one it names refused refunded, the corridor row paying
    /// the sender back and staking nobody; a page settling nothing is
    /// refused (`ET-COR-003`). Permissionless and free.
    CorridorSettle {
        partner: String,
        evidence: Evidence,
    },
    /// **The partner's validator set, read again** on the evidence of more than
    /// two thirds of the set recorded, at a partner height past the recorded
    /// one: the set recorded confirms the record (it renews the set's trusting
    /// period and moves nothing else), and a changed set is followed where
    /// the recorded validators who attested it hold more than a third of its
    /// power. Permissionless and free.
    CorridorSetUpdate {
        partner: String,
        evidence: Evidence,
    },
    /// **The partner's unit, followed** on the evidence of more than a third of
    /// the set recorded that it serves another `v_base` at a partner height
    /// past the one the unit was read at (`corridor::UNIT_PATH`): the rate is
    /// divided by the factor the partner re-denominated by, so a mirror pays
    /// the same in real terms. Permissionless and free. Appended after
    /// `CorridorSetUpdate`, so no earlier variant moves in the consensus
    /// encoding.
    CorridorPartnerUnit {
        partner: String,
        evidence: Evidence,
    },
    /// **The partner's send number `n`, forwarded** on this ledger's corridor
    /// to the next chain of its route (`corridor::forward`): the inbound
    /// corridor row buys from the outbound one the partner's amount at the
    /// corridor's rate, funded only and staking nobody, and a send of this
    /// ledger's own takes the next number toward that chain, the rest of the
    /// route with it; the partner's number is handled at once, its outcome
    /// the onward send's. On the evidence of a page of the partner's line
    /// that covers `n`. Nobody signs it, and it is priced like a mirror, to
    /// the inbound row's budget (`bond::mirror_row`). Appended after
    /// `CorridorPartnerUnit`, so no earlier variant moves in the consensus
    /// encoding.
    CorridorForward {
        partner: String,
        n: u64,
        evidence: Evidence,
    },

    // ------------------------------------------------------------- lifecycle
    /// **Call off a pending exit** (`apply::stay`): the member stays, as if
    /// it had never asked to leave. Refused where no exit is pending. Bonded,
    /// since the request it undoes is free. Appended after `CorridorForward`,
    /// so no earlier variant moves in the consensus encoding.
    Stay {
        member: MemberId,
    },
}

impl Tx {
    /// **The curve operations a transaction carries beyond its signers'
    /// signatures**, each one for every node that checks the transaction: an
    /// attestation for each the corridor evidence holds, and the one proof of
    /// possession a consensus key's registration carries; zero for every
    /// other. A node counts them with the signatures when it bounds what a
    /// block costs a voter.
    pub fn curve_checks(&self) -> usize {
        match self {
            Tx::CorridorMirror { evidence, .. }
            | Tx::CorridorRefuse { evidence, .. }
            | Tx::CorridorSettle { evidence, .. }
            | Tx::CorridorSetUpdate { evidence, .. }
            | Tx::CorridorPartnerUnit { evidence, .. }
            | Tx::CorridorForward { evidence, .. } => evidence.attestations.len(),
            Tx::SetConsensusKey { key: Some(_), .. } => 1,
            _ => 0,
        }
    }

    /// A sale from `debtor` to `creditor` naming no term: a repayment when
    /// `amount` nets in full against what `debtor` owes them by IOU, the row
    /// due earliest first (`sale::repays`).
    pub fn repayment(debtor: MemberId, creditor: MemberId, amount: f64) -> Tx {
        Tx::Sale {
            seller: Party::Member(debtor),
            buyer: Party::Member(creditor),
            amount,
            maturity_epochs: 0,
            arb: None,
            offline: None,
        }
    }

    /// **Every `f64` this transaction carries is a finite number**: an amount,
    /// a weight, a ceiling, a dial's value.
    ///
    /// `apply` refuses a non-finite amount where it books one
    /// (`State::amount_representable`), and the HTTP ingress never decodes
    /// one (JSON has no literal for it), but a validator signs its own
    /// envelopes and streams its blocks in the consensus encoding, which
    /// carries any `f64`. The engine's wire and WAL codec is JSON, which writes
    /// a non-finite `f64` as `null` and refuses to read it back, so one such
    /// value in a proposal, WAL'd by every honest node whatever its verdict,
    /// leaves an entry no restart decodes. So a node asks this before a block
    /// reaches consensus, at the ingress, and as a validity rule.
    ///
    /// Every variant and every field is named, so a new one does not compile
    /// until it is answered here.
    pub fn amounts_finite(&self) -> bool {
        match self {
            Tx::RegisterGuardians { member: _, guardians: _, threshold: _, veto_window_epochs: _ }
            | Tx::RotateRequest { member: _, new_keys: _ }
            | Tx::RotateVeto { member: _ }
            | Tx::RotateFinalize { member: _ }
            | Tx::SetConsensusKey { member: _, key: _, proof: _ }
            | Tx::Exit { member: _ }
            | Tx::Extend { contract: _, new_maturity_epoch: _ }
            | Tx::MarkExpired { contract: _ }
            | Tx::Assent { member: _, proposal: _ }
            | Tx::ForfeitBonds { member: _ }
            | Tx::Withdraw { author: _, proposal: _ }
            | Tx::CorridorMirror { partner: _, n: _, evidence: _, seller: _, maturity_epochs: _, rate_ppb: _ }
            | Tx::CorridorRefuse { partner: _, evidence: _ }
            | Tx::CorridorSettle { partner: _, evidence: _ }
            | Tx::CorridorSetUpdate { partner: _, evidence: _ }
            | Tx::CorridorPartnerUnit { partner: _, evidence: _ }
            | Tx::CorridorForward { partner: _, n: _, evidence: _ }
            | Tx::Stay { member: _ } => true,
            Tx::CorridorSend { sender: _, partner: _, beneficiary: _, amount, maturity_epochs: _, route: _ } => {
                amount.is_finite()
            }
            Tx::ListBeneficiaries { supporter: _, entries } => entries.iter().all(|(_, share)| share.is_finite()),
            Tx::Sale { seller: _, buyer: _, amount, maturity_epochs: _, arb, offline: _ } => {
                amount.is_finite()
                    && arb.as_ref().is_none_or(
                        |ArbTermsWire { arbiters: _, quorum: _, window_epochs: _, award_cap }| award_cap.is_finite(),
                    )
            }
            Tx::DeclareSeed { member: _, seed } => seed.is_finite(),
            Tx::ArbAttest { contract: _, arbiter: _, amount } => amount.is_finite(),
            Tx::Propose { author: _, kind } => match kind {
                ProposalKind::ParamChange { key: _, value } => value.is_finite(),
                ProposalKind::SeedAmendment { amount } => amount.is_finite(),
                ProposalKind::Redenominate { num: _, den: _ }
                | ProposalKind::Suspend { member: _ }
                | ProposalKind::Unsuspend { member: _ }
                | ProposalKind::ValidatorPower { member: _, power: _ }
                | ProposalKind::OpenCorridor {
                    partner_chain_id: _,
                    partner_set: _,
                    partner_height: _,
                    partner_unit: _,
                    forwarding: _,
                }
                | ProposalKind::CloseCorridor { partner_chain_id: _ }
                | ProposalKind::RepointCorridor {
                    partner_chain_id: _,
                    new_chain_id: _,
                    partner_set: _,
                    partner_height: _,
                    partner_unit: _,
                    forwarding: _,
                }
                | ProposalKind::CorridorRate { partner_chain_id: _, rate_ppb: _ }
                | ProposalKind::CorridorForwards { partner_chain_id: _, forwarding: _ } => true,
            },
        }
    }
}
