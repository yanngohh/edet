//! **Why the ingress did not queue an envelope**, named the way the ledger
//! names a refusal, so the member reads which screen refused it.
//!
//! `/tx` (and a completing `/pending/sign`) answers `queued: false` with the
//! code beside it (`refused`). Where the ledger already has a code meaning the
//! same refusal, the ingress answers with it: a window past the longest
//! `apply` admits is `ET-TX-003`, an amount that is not a number
//! `ET-CTR-004`, an id the ledger never issued the code `names_issued_ids`
//! returns, the bond screen the code the gate refuses with on that state
//! (`bond::screen_with_cache`), and an envelope that authorises nothing
//! `ET-MEM-003`, which `apply` refuses it with. The codes below are the
//! screens no transition runs: they never reach a block, so the ledger's list
//! (`edet_state::errors`) does not hold them, and the wallet gives each its
//! words (`ui/wallet/src/locales/en.json`, `errors`; the client's refusal
//! audit reads this file beside the ledger's).
//!
//! Every code here is returned by `serve::driver::submit` or
//! `NodeCore::submit`, and each has a test naming it there; `ET-ING-006` is
//! also the outcome an envelope's hash and id answer with
//! (`NodeCore::settle_dry_run`).

use edet_state::errors::Code;

/// A signature that does not verify against the key it names over this
/// chain's id, or a signed class whose envelope names no signer
/// (`SignedTx::is_authenticated`).
pub const ET_SIG_UNVERIFIED: Code = "ET-SIG-001";
/// More signers, signatures or bytes than one envelope may carry
/// (`block::envelope_bytes`, `http::MAX_SIGNERS`): what no block may hold.
pub const ET_ING_TOO_LARGE: Code = "ET-ING-001";
/// The canonical signer's bucket is empty (`core::tx_rate_key`): a rate, so
/// the same envelope is taken a few seconds later.
pub const ET_ING_RATE: Code = "ET-ING-002";
/// This node holds the envelope already, waiting for a block, or committed it
/// a moment ago: it is on its way, and its outcome says where it landed.
pub const ET_ING_DUPLICATE: Code = "ET-ING-003";
/// The canonical signer holds its share of the mempool
/// (`mempool::MAX_PER_SIGNER`, `MAX_PER_SIGNER_WHEN_FULL` past the mark).
pub const ET_ING_SHARE: Code = "ET-ING-004";
/// The mempool is full and nobody holds more than its share to give way.
pub const ET_ING_FULL: Code = "ET-ING-005";
/// This node's proposer left the envelope out of a block: applied, it would
/// have left the ledger in a state the audit refuses, or panicked
/// (`replica::dry_run`). Nothing was recorded; it is refused here for its
/// window (`mempool::EXCLUDED_PER_SIGNER`), and the audit's clause is in the
/// operator's log, never in an answer.
pub const ET_ING_EXCLUDED: Code = "ET-ING-006";

/// The code a refused submission answers with: one of the above, or the
/// ledger's.
pub type Refused = Code;
