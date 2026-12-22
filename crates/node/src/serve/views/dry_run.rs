//! The dry run of a transaction: what it would cost, who must sign it, the outcome of a
//! submitted one, and the digest a signer signs.

use serde_json::{json, Value};

use edet_state::types::{Owed, Party};
use edet_state::State;

use crate::serve::core::{NodeCore, ReadBase, ReadSide};
use crate::serve::http::MAX_SIGNERS;
use crate::serve::pending::{ed25519_verify, PendingPool};

/// Dry-run a transaction against a clone of current state at `now_secs`.
/// Lets a client surface the exact rejection code before submitting —
/// commit-time apply failures are otherwise silent from the client's side.
///
/// Mirrors what the commit path actually does — computes the envelope id
/// against THIS node's `chain_id` and passes it (with the envelope's own
/// `not_after_epoch`) into `apply`, so a dry-run against an already-applied
/// id correctly reports `ET_TX_REPLAY` instead of whatever the transaction's
/// content alone would have produced.
///
/// **It executes as the signers who signed, and no one else**
/// (`counted_signers`): the caller's own keys, and a claimed key only with a
/// signature over this envelope's digest — in the request, or already held
/// by this node's pending pool.
///
/// The whole check for an in-process caller holding the node lock: the four
/// steps the HTTP handler takes with no node lock (`check_tx_begin`,
/// `Verify::verify`, `check_tx_prepare`, `Checked::finish`), in a row, read on
/// the replica's own ledger and dry-run on the published copy
/// (`NodeCore::read_base`).
pub fn check_tx(core: &NodeCore, tx: &crate::block::SignedTx, now_secs: u64, viewer: Option<u64>) -> Value {
    let live = &core.replica.state;
    match check_tx_begin(&core.reads, live, tx, viewer) {
        Begun::Done(v) => v,
        Begun::Throttled { bond } => Checked::Throttled { bond }.finish(now_secs),
        Begun::Verify(v) => {
            let verified = v.verify();
            check_tx_prepare(&core.reads, live, core.read_base(), tx, verified).finish(now_secs)
        }
    }
}

/// What `check_tx` knows once it has read who is asking: an answer, a refusal
/// to copy the ledger, or the signatures still to verify, with no lock held,
/// before anything sealed is read.
pub enum Begun {
    Done(Value),
    Throttled { bond: Value },
    Verify(Box<Verify>),
}

/// A party's dry run with its token taken and its claimed signers not yet
/// verified: the digest, and the `(index, key, signature)` triples the cheap
/// reads could not count — neither the caller's own key nor a signature the
/// pending pool already verified over this digest.
pub struct Verify {
    tx_id: [u8; 32],
    viewer: u64,
    signers: usize,
    to_verify: Vec<(usize, edet_state::types::Key, Vec<u8>)>,
}

/// Which claimed signers a signature in the request stood behind, verified
/// off the lock.
pub struct Verified {
    tx_id: [u8; 32],
    viewer: u64,
    signed: Vec<bool>,
}

impl Verify {
    /// The curve work, with no lock held: one Ed25519 verification per
    /// claimed signer the cheap reads did not already count, at most
    /// `http::MAX_SIGNERS`, each over the envelope's digest.
    pub fn verify(self) -> Verified {
        let Verify { tx_id, viewer, signers, to_verify } = self;
        let mut signed = vec![false; signers];
        for (i, key, sig) in to_verify {
            signed[i] = ed25519_verify(&key, &tx_id, &sig);
        }
        Verified { tx_id, viewer, signed }
    }
}

/// What `check_tx` has once it has read the node: an answer, or a dry run to
/// execute on its own copy of the ledger. The dry run runs off the node lock:
/// a transition's cost is the ledger's to bound, and one slow dry run held
/// under the lock would hold every block the engine commits behind it. So does
/// its copy, taken from the one the last commit that wrote published
/// (`NodeCore::publish`). A copy is the whole ledger all the same, so a party
/// takes a dry run only from its own bucket (`ReadSide::allow_dry_run`):
/// empty, the answer is `Throttled`, which the HTTP surface serves as 429 and
/// an in-process caller as the public quote.
pub enum Checked {
    Done(Value),
    DryRun(Box<DryRun>),
    Throttled { bond: Value },
}

/// A dry run of one envelope, from the published copy of the ledger
/// (`NodeCore::publish`), which it copies again for itself off the lock.
pub struct DryRun {
    base: ReadBase,
    tx: edet_state::Tx,
    tx_id: [u8; 32],
    not_after_epoch: u64,
    signers: Vec<edet_state::types::Key>,
    bond: Value,
    #[cfg(test)]
    gauge: std::sync::Arc<crate::serve::core::DryRunGauge>,
}

impl Checked {
    /// The answer: executed here, outside any lock, where it is a dry run.
    pub fn finish(self, now_secs: u64) -> Value {
        match self {
            Checked::Done(v) => v,
            Checked::Throttled { bond } => json!({ "bond": bond, "throttled": true }),
            Checked::DryRun(d) => {
                #[cfg(test)]
                let _slot = d.gauge.enter();
                #[cfg(test)]
                let DryRun { base, tx, tx_id, not_after_epoch, signers, bond, gauge: _ } = *d;
                #[cfg(not(test))]
                let DryRun { base, tx, tx_id, not_after_epoch, signers, bond } = *d;
                let mut st = base.state().clone();
                drop(base);
                st.begin_block(now_secs);
                // Rows the boundary opened are not this transaction's: what
                // it books is numbered from here.
                let first = st.next_contract;
                let sale = matches!(tx, edet_state::Tx::Sale { .. });
                match edet_state::apply(&mut st, tx, tx_id, not_after_epoch, &signers, now_secs) {
                    Ok(()) => {
                        let mut out = json!({ "ok": true, "bond": bond });
                        if let Some(booked) = sale.then(|| booked(&st, first)).flatten() {
                            out["booked"] = booked;
                        }
                        out
                    }
                    Err(e) => json!({ "ok": false, "code": e.0, "bond": bond }),
                }
            }
        }
    }
}

/// **What a sale's dry run booked on its copy**, read off the row it opened:
/// the cover and the IOU part, in major units, summing to the row's
/// `original`, what the buyer owes — what the buy form shows as "covered X,
/// Y as an IOU". `None`, and the key absent, where the sale booked nothing: a
/// repayment in kind, a payment down, a purchase a balance paid in full.
///
/// **An offline purchase's split is the one its buyer's count orders**
/// (`edet_state::count`): the copy applies the purchase as signed, so inside
/// its cover window the cover is no more than its stretch claims and none of
/// what the buyer's own offline promises below it hold, and past it none.
///
/// Served only beside `ok`: the outcome reaches only a party to the draft or
/// a validator (`check_tx_begin`), and the dry run executes only as the
/// signers who signed this envelope (`counted_signers`), so a sale books on
/// the copy only once every party it names has signed. These figures reach
/// nobody who has not consented to them.
fn booked(st: &edet_state::State, first: edet_state::types::ContractId) -> Option<Value> {
    let row = st
        .contracts
        .range(first..)
        .map(|(_, c)| c)
        .find(|c| c.owed == Owed::Purchase && c.debtor != c.creditor)?;
    let covered = row.original.saturating_sub(row.uncovered);
    Some(json!({
        "covered": edet_state::State::from_minor(covered),
        "uncovered": edet_state::State::from_minor(row.uncovered),
    }))
}

/// The bond quote anybody is served: the class's price without reading any
/// party's book (`bond::public_multiple`), and where the ledger may waive it
/// on a book the quote did not read (a sale, a seed lowering short of a step),
/// `at_most`, since the price it states is then a ceiling.
fn public_bond(live: &edet_state::State, tx: &edet_state::Tx) -> Value {
    let mut bond = json!({
        "amount": edet_state::bond::public_multiple(live, tx) * live.params.bond_unit(),
        "release_epochs": live.params.bond_release_epochs,
    });
    if edet_state::bond::public_is_ceiling(live, tx) {
        bond["at_most"] = json!(true);
    }
    bond
}

/// Step one, under the lock: who the caller is, the dry-run token, and what
/// is left to verify. **Nothing sealed is read and no signature verified
/// before the caller's own bucket has paid** (`ReadSide::allow_dry_run`): the
/// party gate reads which member holds which claimed key, the token is taken,
/// and only then the digest and the pool are asked. `live` is the ledger it
/// reads: as published (`ReadBase`) for a caller with no node lock, the
/// replica's own for one holding it.
pub fn check_tx_begin(reads: &ReadSide, live: &State, tx: &crate::block::SignedTx, viewer: Option<u64>) -> Begun {
    // **Who the caller is, decided BEFORE anything is cloned.** The whole
    // ledger is copied to dry-run a transaction on, and an anonymous caller
    // never reaches the dry run — so cloning first hands one unauthenticated
    // request a copy of the entire state per call. Both reads are cheap map
    // lookups.
    // The OUTCOME is disclosed only to a party to this transaction (or a
    // validator); the bond quote is public and always returned. A refusal
    // code is a function of every party's private position, so to an
    // anonymous caller it would be a probe of whichever member the draft
    // names. What can be trusted here is who the CALLER authenticated as, and
    // **a party is a member whose signature the transaction requires**
    // (`required_signers`), never a key the draft's author listed in its
    // envelope: listed beside a crank or another member's self-act, it made
    // any member a party to a draft that reads somebody else's guardian set,
    // pending rotation or panel. A crank requires nobody's signature, so its
    // outcome is answered to validators alone; its success is anybody's to
    // see once it commits.
    let party = viewer.is_some_and(|v| live.validators.contains_key(&v) || required_signers(live, &tx.tx).contains(&v));
    let public = public_bond(live, &tx.tx);
    let (true, Some(viewer)) = (party, viewer) else {
        return Begun::Done(json!({ "bond": public }));
    };
    // More claimed signers than any ingress verifies is no envelope: refused on
    // the count, before a token or a curve operation is spent on it.
    if tx.signers.len() > MAX_SIGNERS || tx.signatures.len() > MAX_SIGNERS {
        return Begun::Done(json!({ "bond": public }));
    }
    // A dry run copies the whole ledger, and the verifications before it are
    // a curve operation per claimed signer: one token of the viewer's own
    // bucket for both, taken before either, and the public quote alone when
    // it is empty.
    if !reads.allow_dry_run(viewer) {
        return Begun::Throttled { bond: public };
    }
    let Ok(tx_id) = tx.id(&live.chain_id) else {
        let mut bond = public;
        bond["allowance_applies"] = json!(edet_state::bond::allowance_applies(live, &tx.tx));
        return Begun::Done(json!({ "ok": false, "code": edet_state::errors::ET_TX_UNDIGESTABLE, "bond": bond }));
    };
    let pool = reads.pending();
    let counted = |k: &edet_state::types::Key| signs_for(live, k) == Some(viewer) || pool.holds_signature(&tx_id, k);
    let to_verify = tx
        .signers
        .iter()
        .enumerate()
        .filter(|&(_, k)| !counted(k))
        .filter_map(|(i, k)| tx.signatures.get(i).map(|sig| (i, *k, sig.clone())))
        .collect();
    Begun::Verify(Box::new(Verify { tx_id, viewer, signers: tx.signers.len(), to_verify }))
}

/// Step three: the quote, read on `live` as far as the signers who signed
/// allow (`quoted_multiple`), and the dry run on `base`, the published copy of
/// the ledger. `live` is that copy for a caller with no node lock, the
/// replica's own ledger for one holding it.
pub fn check_tx_prepare(
    reads: &ReadSide,
    live: &State,
    base: ReadBase,
    tx: &crate::block::SignedTx,
    verified: Verified,
) -> Checked {
    let Verified { tx_id, viewer, signed } = verified;
    let signers = counted_signers(live, &reads.pending(), tx, &tx_id, viewer, &signed);
    // What this transition class reserves, read off the SAME schedule the
    // gate enforces (`bond::bond_multiple`) rather than a table duplicated
    // client-side — a second copy would drift the first time the schedule
    // moved, and a wallet quoting a stale number is worse than one quoting
    // none. Computed before `apply`, which mutates `st`.
    //
    // The schedule's multiple for this very draft only as far as the members
    // whose sealed figures it reads have consented to it (`quoted_multiple`);
    // otherwise the class's price, marked `at_most`. Never the payer's
    // headroom, remaining allowance, or a yes/no affordability verdict —
    // those ride `full_access` on `/member/:id`, and repeating them here
    // would make this a probe for any member's write ceiling.
    //
    // Reported on the rejection paths too — an `ET-BND-001` reply that also
    // carries the amount is what lets the client say how far short it fell.
    let (multiple, at_most) = quoted_multiple(live, &tx.tx, viewer, &signers);
    let mut bond = json!({
        "amount": multiple * live.params.bond_unit(),
        "release_epochs": live.params.bond_release_epochs,
    });
    if at_most {
        bond["at_most"] = json!(true);
    }
    // **Whether the allowance can apply at all** — a fact about the draft the
    // caller is holding, not about anybody's private position, and served only
    // to a party because it reads which keys the state already seats. Without
    // it a wallet holding a full allowance tells its member a seating trade is
    // free, and the ledger then refuses it: the allowance is consulted only
    // where nothing is seated (`bond::due_with_cache`).
    bond["allowance_applies"] = json!(edet_state::bond::allowance_applies(live, &tx.tx));
    // **The dry run asks the gate no more than the quote did.** The gate
    // prices a sale on the very readings the quote withheld (`bond::due` reads
    // `bond_multiple`), so where the quote is the class's price and the
    // schedule's is zero, the outcome would say what the quote does not: a
    // caller who cannot pay the bond is refused at the gate exactly when the
    // sale is NOT free. Such a draft lacks the signature of a party it names
    // (`quoted_multiple` reads everything once both parties have signed), so
    // its dispatch refuses it for that signature whatever the gate says, and
    // it is run priced as its class (`priced_as_class`): the gate's verdict at
    // the public price, then the signature refusal.
    let run = if multiple > edet_state::bond::bond_multiple(live, &tx.tx) {
        priced_as_class(live, &tx.tx)
    } else {
        tx.tx.clone()
    };
    Checked::DryRun(Box::new(DryRun {
        base,
        tx: run,
        tx_id,
        not_after_epoch: tx.not_after_epoch,
        signers,
        bond,
        #[cfg(test)]
        gauge: reads.dry_run_gauge.clone(),
    }))
}

/// **The multiple a party is quoted, read only as far as consent reaches**,
/// and whether it is a ceiling (`at_most`).
///
/// The schedule (`bond::bond_multiple`) prices two sales at zero, and each
/// reads figures sealed to the parties: `sale::repays` the rows the seller
/// owes the buyer by IOU, which only the two of them see; `sale::pays_down`
/// the buyer's negative debt and every row of the seller's book, with the
/// installment floor. Claimed signers are the draft's author's to write, so a
/// member owing an accomplice an IOU, posting `Sale { seller: itself, buyer:
/// victim }` signed by itself alone, read the victim's exact balance from
/// whether a bisected amount quoted free — twenty reads — and with the roles
/// swapped, the victim's whole debt.
///
/// So the exact schedule is quoted only where every member whose sealed figure
/// it reads has consented to THIS envelope — signed its digest (in the
/// request or in the pool), or is the caller: `repays` to either party, whose
/// own rows they are, or once both have signed; `pays_down` only once both
/// have. Anything else is the class's price, which is a ceiling (`at_most`):
/// the ledger may still find the sale free when it commits. A validator,
/// which reads every amount anyway, is quoted the schedule.
fn quoted_multiple(
    st: &edet_state::State,
    tx: &edet_state::Tx,
    viewer: u64,
    signers: &[edet_state::types::Key],
) -> (f64, bool) {
    if let edet_state::Tx::DeclareSeed { member, .. } = tx {
        // The floor a lowering may land on is the seed member's own figure:
        // read for the member, whoever signed this envelope for it, and for a
        // validator, which reads every amount anyway.
        let consented = viewer == *member
            || st.validators.contains_key(&viewer)
            || signers.iter().any(|k| signs_for(st, k) == Some(*member));
        return if consented {
            (edet_state::bond::bond_multiple(st, tx), false)
        } else {
            (edet_state::bond::public_multiple(st, tx), edet_state::bond::public_is_ceiling(st, tx))
        };
    }
    let edet_state::Tx::Sale { seller, buyer, amount, arb: None, .. } = tx else {
        return (edet_state::bond::bond_multiple(st, tx), false);
    };
    if st.validators.contains_key(&viewer) {
        return (edet_state::bond::bond_multiple(st, tx), false);
    }
    let member_of = |p: &Party| match p {
        Party::Member(id) => st.members.contains_key(id).then_some(*id),
        Party::Key(k) => st.member_of_key(k),
    };
    // A party with no row: neither waiver can hold, and the schedule reads
    // nothing sealed to say so.
    let (Some(s), Some(b)) = (member_of(seller), member_of(buyer)) else {
        return (edet_state::bond::bond_multiple(st, tx), false);
    };
    let consented = |id: u64| id == viewer || signers.iter().any(|k| signs_for(st, k) == Some(id));
    let both = consented(s) && consented(b);
    if (both || viewer == s || viewer == b) && edet_state::repays(st, seller, buyer, *amount).is_some() {
        return (0.0, false);
    }
    if both && edet_state::pays_down(st, seller, buyer, *amount).is_some() {
        return (0.0, false);
    }
    (1.0, !both)
}

/// **The same sale priced as its class**: a panel term on it, which the
/// schedule never waives (`bond::bond_multiple` reads the book only for a sale
/// without one), and which its dispatch never reaches, since the party that
/// has not signed is refused first (`sale::sale` checks both signatures before
/// the panel). **A seed lowering the floor could waive is priced as a
/// restatement of the declaration**, which no floor waives and which its
/// dispatch never reaches either, the member not having signed it. Every other
/// variant is returned as it is.
///
/// What the gate asks of the copy is what it asks of the original at the
/// class's price: the payers are the signers, the seats the parties, and a
/// sale is about no single row. One draft answers differently: a repayment its
/// buyer's guardians signed for, dry-run by a caller who is neither party,
/// reads `ET-MEM-003` here where the ledger would net it — the caller is not
/// shown the rows that make it a repayment.
fn priced_as_class(st: &edet_state::State, tx: &edet_state::Tx) -> edet_state::Tx {
    match tx {
        edet_state::Tx::DeclareSeed { member, .. } => edet_state::Tx::DeclareSeed {
            member: *member,
            seed: edet_state::State::from_minor(st.seed_members.get(member).copied().unwrap_or(0)),
        },
        edet_state::Tx::Sale { seller, buyer, amount, maturity_epochs, arb: None, offline } => edet_state::Tx::Sale {
            seller: *seller,
            buyer: *buyer,
            amount: *amount,
            maturity_epochs: *maturity_epochs,
            arb: Some(edet_state::types::ArbTermsWire {
                arbiters: Default::default(),
                quorum: 0,
                window_epochs: 0,
                award_cap: 0.0,
            }),
            offline: *offline,
        },
        other => other.clone(),
    }
}

/// **The signers a dry run executes as**: the claimed keys that belong to the
/// caller, and any other claimed key only where a signature over this
/// envelope's digest stands behind it — in the request's own `signatures`
/// (aligned with `signers`, verified off the lock: `Verify::verify`), or in
/// this node's pending pool, which verified it on the way in.
///
/// **A claimed key is not a signature.** Counted on the claim alone, a dry run
/// executes as if the named member had signed, and every refusal code then
/// reads that member's private position on behalf of whoever named them: the
/// bond gate bills the first signer in canonical order who can pay, so a
/// broke caller naming a victim beside themselves learns whether the victim's
/// headroom covers the bond, and a `Sale` naming a victim as buyer answers
/// whether the community can carry them. The party gate
/// cannot close that: the caller IS a party to the draft they wrote. A
/// signature over the digest is the named member's consent to THIS envelope,
/// which is the same consent the commit would need before it said anything.
///
/// A draft whose co-signers have not signed yet therefore dry-runs as far as
/// the caller's own half: the gate billed to them, then `ET-MEM-003` where
/// the transition asks for a signature it does not have.
///
/// The caller's own keys are read here on the ledger the draft is priced on:
/// a key a rotation moved counts for its holder there.
fn counted_signers(
    st: &State,
    pool: &PendingPool,
    tx: &crate::block::SignedTx,
    digest: &[u8; 32],
    viewer: u64,
    verified: &[bool],
) -> Vec<edet_state::types::Key> {
    tx.signers
        .iter()
        .enumerate()
        .filter(|&(i, k)| {
            signs_for(st, k) == Some(viewer)
                || pool.holds_signature(digest, k)
                || verified.get(i).copied().unwrap_or(false)
        })
        .map(|(_, k)| *k)
        .collect()
}

/// **The members whose signature a transaction requires**, read off the
/// transaction and the live state as each transition asks for them: the
/// member a self-act names, a sale's two parties (a party named by a seated
/// key resolves to its holder), an extension's debtor and creditor, the
/// arbiter of an attestation, the beneficiary of a mirror, and the guardians a
/// rotation request counts. A crank — a finalize, a forfeiture, a default
/// marked, a corridor's refusal, settlement, set, unit or forward — requires
/// none. The party gate of a dry run (`check_tx_begin`).
fn required_signers(st: &edet_state::State, tx: &edet_state::Tx) -> Vec<u64> {
    use edet_state::Tx;
    let of = |p: &Party| match p {
        Party::Member(id) => Some(*id),
        Party::Key(k) => st.member_of_key(k),
    };
    match tx {
        Tx::RegisterGuardians { member, .. }
        | Tx::RotateVeto { member }
        | Tx::SetConsensusKey { member, .. }
        | Tx::Exit { member }
        | Tx::DeclareSeed { member, .. }
        | Tx::Assent { member, .. }
        | Tx::Stay { member } => vec![*member],
        Tx::ListBeneficiaries { supporter, .. } => vec![*supporter],
        Tx::Propose { author, .. } | Tx::Withdraw { author, .. } => vec![*author],
        Tx::CorridorSend { sender, .. } => vec![*sender],
        Tx::ArbAttest { arbiter, .. } => vec![*arbiter],
        Tx::Sale { seller, buyer, .. } => [of(seller), of(buyer)].into_iter().flatten().collect(),
        Tx::CorridorMirror { seller, .. } => of(seller).into_iter().collect(),
        Tx::Extend { contract, .. } => st
            .contracts
            .get(contract)
            .map(|c| vec![c.debtor, c.creditor])
            .unwrap_or_default(),
        Tx::RotateRequest { member, .. } => st
            .members
            .get(member)
            .and_then(|m| m.guardian.as_ref())
            .map(|g| g.guardians.iter().copied().collect())
            .unwrap_or_default(),
        Tx::RotateFinalize { .. }
        | Tx::MarkExpired { .. }
        | Tx::ForfeitBonds { .. }
        | Tx::CorridorRefuse { .. }
        | Tx::CorridorSettle { .. }
        | Tx::CorridorSetUpdate { .. }
        | Tx::CorridorPartnerUnit { .. }
        | Tx::CorridorForward { .. } => Vec::new(),
    }
}

/// **The member a key signs for**: the one that holds it among the keys it
/// signs with (`Member::has_key`). A key a guardian rotation retired still
/// names its account (`State::member_of_key`) and signs for nobody, so it
/// makes nobody a party to a draft and counts as nobody's signature.
fn signs_for(st: &edet_state::State, key: &edet_state::types::Key) -> Option<u64> {
    st.member_of_key(key)
        .filter(|id| st.members.get(id).is_some_and(|m| m.has_key(key)))
}

/// Whatever this replica knows about a submitted transaction, by its
/// content hash: `"ok"` if it committed and applied cleanly,
/// `"rejected"` with the ET code if it committed but was rejected at
/// apply-time (silent from the ingress's point of view otherwise —
/// `/tx` only reports whether it was QUEUED, never whether it later
/// stuck), `"pending"` if it is still queued, uncommitted, or `"unknown"`
/// if none of the above (bad hash, never seen, or evicted from the bounded
/// outcome window).
///
/// **It is told to the ones who signed the transaction, to a validator, and,
/// for an envelope nobody signed (a crank), to anybody**; to every other
/// caller, an anonymous one included, a hash the node holds answers as one it
/// does not. The hash is in the request line, which a hop on plain HTTP reads
/// whatever the credential seals, and the answer is the ledger's own code for
/// the refusal (a capacity refusal of a purchase says what its buyer could
/// not cover), so an answer anyone holding the hash could ask for told the
/// hop what the member's sealed poll hid. Keyed by a hash only the submitter
/// can compute ahead of the commit, and by the digest every signer signed
/// (`SignedTx::id`), which a co-signer who did not submit holds. "pending" is
/// answered for the hash only: the mempool is keyed by it.
pub fn tx_outcome(core: &NodeCore, hash_hex: &str, viewer: Option<&Party>) -> Value {
    tx_outcome_on(&core.reads, &core.replica.state, hash_hex, viewer)
}

/// `tx_outcome` with no node lock: the read side's outcomes and queue, and
/// `st`, the ledger as published, for who the signers are.
pub fn tx_outcome_on(reads: &ReadSide, st: &State, hash_hex: &str, viewer: Option<&Party>) -> Value {
    let unknown = json!({ "status": "unknown" });
    let Some(h) = crate::block::unhex32(hash_hex) else {
        return unknown;
    };
    if let Some((outcome, signers)) = reads.outcome(&h) {
        if !outcome_is_told_to(st, viewer, &signers) {
            return unknown;
        }
        return match outcome {
            Ok(()) => json!({ "status": "ok" }),
            Err(e) => json!({ "status": "rejected", "code": e.0 }),
        };
    }
    match reads.queued_signers(&h) {
        Some(signers) if outcome_is_told_to(st, viewer, &signers) => json!({ "status": "pending" }),
        _ => unknown,
    }
}

/// **Who is told what became of a transaction** (`tx_outcome`): a caller whose
/// credential names a key that signed it, or the member that key belongs to,
/// a validator, or anybody where nobody signed it. A key a rotation retired
/// still names its account (`State::member_of_key`), so the account that signed
/// is told what became of it after the rotation.
pub(super) fn outcome_is_told_to(
    st: &edet_state::State,
    viewer: Option<&Party>,
    signers: &[edet_state::types::Key],
) -> bool {
    if signers.is_empty() {
        return true;
    }
    match viewer {
        None => false,
        Some(Party::Key(key)) => signers.contains(key),
        Some(Party::Member(id)) => {
            st.validators.contains_key(id) || signers.iter().any(|key| st.member_of_key(key) == Some(*id))
        }
    }
}

/// The body of a `/tx/digest` request: the caller supplies its own
/// `nonce`/`not_after_epoch` — the digest depends on both, and only the
/// signer can choose them — so the response is the digest for THIS EXACT
/// envelope, not for `tx` alone.
#[derive(serde::Deserialize)]
pub struct TxDigestReq {
    pub tx: edet_state::Tx,
    pub nonce: [u8; 16],
    pub not_after_epoch: u64,
}

/// The signing payload for a transaction envelope, as hex, bound to
/// `chain_id`. **A harness convenience, not a wallet's signing path.** A
/// wallet that signed what a node it reads hands it would be signing on that
/// node's word: a node reached through a `custom` URL can answer with the
/// digest of `Sale { seller: attacker, buyer: victim, amount: 10000 }`
/// and collect a valid signature, and `/tx/check` is no defence because the
/// same node answers it. So the wallet computes the digest on the device
/// (`ui/wallet/src/lib/txdigest.ts`, cross-pinned to `block::tx_digest` by `just
/// tx-digest-check`), and a test forbids any client module from reaching for
/// this route. What is served here serves the e2e harnesses in `ui/wallet/scripts/`,
/// which hold no member's secret and drive a node they started themselves.
pub fn tx_digest(chain_id: &str, req: &TxDigestReq) -> Value {
    match crate::block::tx_digest(chain_id, &req.tx, &req.nonce, req.not_after_epoch) {
        Ok(d) => json!({ "digest": crate::block::hex32(&d) }),
        Err(e) => json!({ "error": e.to_string() }),
    }
}
