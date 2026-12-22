/**
 * A transaction as signed and submitted: the signed form, the plan, the dry-run check, the
 * inclusion proof, the outcome read and the submission.
 */

import { derivePublicKey, signDigest } from "../crypto";
import { parseProof, verifyProof } from "../proof";
import type { Key, Party } from "./party";
import { POOL_POST_TIMEOUT_MS, answerJson, credentialFor, postSealed, read } from "./transport";
import type { ArbTermsView, CheckResult, Evidence, ProofReply, SubmitResult, TxOutcomeView } from "./views";

// -------------------------------------------------------------- signing ----

export interface SignedTx {
    tx: Record<string, unknown>;
    /** Makes an otherwise byte-identical resubmission of `tx` a distinct
     *  signed envelope. Client-chosen (CSPRNG), never derived. */
    nonce: number[];
    /** Last epoch this envelope may still apply in (inclusive). */
    not_after_epoch: number;
    signers: Key[];
    signatures: number[][];
}

/**
 * A stretch of a member's count, `(lo, hi]` in minor units
 * (`crates/state/src/types.rs::Stretch`): the part of the running total of
 * cover the member promised with no node answering that a purchase claims.
 */
export interface StretchWire {
    lo: number;
    hi: number;
}

/**
 * What a purchase made with no node answering adds
 * (`crates/state/src/types.rs::OfflineTerms`): the epoch of the pass the
 * seller read, then the stretch of the buyer's count the purchase claims.
 */
export interface OfflineTermsWire {
    pass_epoch: number;
    stretch: StretchWire;
}

/** A transaction plus the member ids whose signatures it requires. */
/**
 * The transaction alphabet, mirroring `crates/state/src/tx.rs` variant for
 * variant.
 *
 * Typed, and that is the whole point of it existing. A `Record<string,
 * unknown>` lets the client build transitions the protocol does not have —
 * `Vouch`, `AdmitMember`, `PromoteMember` survive a whole model change in the
 * UI without a single compile error, and a member clicking them has their
 * transaction refused at decode by every node on the network. A union costs one place to update when the alphabet
 * changes, and pays for itself the first time the alphabet changes.
 *
 * Field names are the wire names (`bincode`/`serde` on the node side), so this
 * is deliberately not camelCase: it is a serialization contract, not an
 * ergonomic API. The builders below are where the ergonomics live.
 */
export type Tx =
    | { DeclareSeed: { member: number; seed: number } }
    | { Extend: { contract: number; new_maturity_epoch: number } }
    | { MarkExpired: { contract: number } }
    | { ArbAttest: { contract: number; arbiter: number; amount: number } }
    | {
          Sale: {
              seller: Party;
              buyer: Party;
              amount: number;
              maturity_epochs: number;
              arb: ArbTermsView | null;
              offline?: OfflineTermsWire | null;
          };
      }
    | { Exit: { member: number } }
    | {
          RegisterGuardians: {
              member: number;
              guardians: number[];
              threshold: number;
              veto_window_epochs: number;
          };
      }
    | { RotateRequest: { member: number; new_keys: Key[] } }
    | { RotateVeto: { member: number } }
    | { RotateFinalize: { member: number } }
    | { SetConsensusKey: { member: number; key: Key | null; proof: number[] } }
    | { ListBeneficiaries: { supporter: number; entries: [number, number][] } }
    | { Propose: { author: number; kind: Record<string, unknown> } }
    | { Assent: { member: number; proposal: number } }
    | { ForfeitBonds: { member: number } }
    | { Withdraw: { author: number; proposal: number } }
    | { CorridorSend: { sender: number; partner: string; beneficiary: Key; amount: number; maturity_epochs: number; route: string[] } }
    | { CorridorMirror: { partner: string; n: number; evidence: Evidence; seller: Party; maturity_epochs: number; rate_ppb: number } }
    | { CorridorRefuse: { partner: string; evidence: Evidence } }
    | { CorridorSettle: { partner: string; evidence: Evidence } }
    | { CorridorSetUpdate: { partner: string; evidence: Evidence } }
    | { CorridorPartnerUnit: { partner: string; evidence: Evidence } }
    | { CorridorForward: { partner: string; n: number; evidence: Evidence } }
    | { Stay: { member: number } };

export interface TxPlan {
    tx: Tx;
    /**
     * The parties whose signatures this transaction wants.
     *
     * Parties rather than member ids: a trade may name a
     * counterparty by KEY, and the key's holder is exactly who has to sign for
     * it. Every other builder names members, and `asMember` is the whole of the
     * difference at those call sites.
     */
    signers: Party[];
    /** Distinct signers needed (threshold actions); default = all of them. */
    minSigs?: number;
    /**
     * Whether a purchase's seller was named by the validators
     * (`resolve.ts::Lookup`). **A purchase is signed only for `true`**
     * (`submit.ts::requireConfirmedSeller`): `false` and absent are refused at
     * the signature, so a builder that forgets the field signs nothing. Any
     * other plan has no seller to look up, and absent says nothing.
     */
    sellerConfirmed?: boolean;
}

/** Rejection from the node's dry-run check, carrying the protocol code. */
export class TxRejectedError extends Error {
    code: string;
    constructor(code: string) {
        super(`transaction rejected: ${code}`);
        this.name = "TxRejectedError";
        this.code = code;
    }
}

/**
 * **No signing payload is fetched from a node here, and there must never be
 * one.**
 *
 * A `txDigest` that asked the node's digest route and returned the bytes to
 * sign is justified only by "the embedded node IS the wallet's own code", and
 * this client embeds no node: it reads one the member chooses, and a node
 * reached through `custom` can answer with the digest of a different envelope
 * and collect a valid signature over it.
 *
 * The digest is computed on the device (`lib/txdigest.ts`), cross-pinned to
 * `block.rs::tx_digest` by generated vectors. The node's route exists for the
 * e2e harnesses in `ui/wallet/scripts/`, which are not wallets and hold no member's
 * secret; `blind-signing.test.ts` gates that no client module reaches for it.
 *
 * For the same reason there is no `signPlan` or `submitChecked` taking a
 * `base` to fetch a digest through: a signing path nothing calls is a signing
 * path nobody reviews.
 */

/**
 * Sign a plan over a known digest (pure — unit-testable). `nonce` and
 * `notAfterEpoch` are the envelope fields the digest was computed over
 * (C2) — the caller fixes them ONCE per signing intent (see `randomNonce`'s
 * doc comment) and every co-signer of the same intent must pass the SAME
 * values back in, never regenerate them.
 */
export function signPlanWithDigest(
    plan: TxPlan,
    digest: Uint8Array,
    nonce: number[],
    notAfterEpoch: number,
    secretOf: (party: Party) => Uint8Array,
): SignedTx {
    const seen = new Set<string>();
    const signers: Key[] = [];
    const signatures: number[][] = [];
    for (const party of plan.signers) {
        const tag = JSON.stringify(party);
        if (seen.has(tag)) continue;
        seen.add(tag);
        const secret = secretOf(party);
        signers.push(derivePublicKey(secret));
        signatures.push(signDigest(digest, secret));
    }
    return { tx: plan.tx, nonce, not_after_epoch: notAfterEpoch, signers, signatures };
}

/**
 * Dry-run a draft against the node's current state.
 *
 * Authenticated, like a read: the node discloses the VERDICT only to a party
 * to the transaction, because a rejection code is otherwise a probe of the
 * private position of whoever the draft names. For the same reason it
 * executes only as the signers who SIGNED — the caller's own keys, and any
 * other claimed key with a signature over the envelope's digest (here or in
 * the pending pool) — so a draft naming a member beside the caller cannot
 * read, say, whether that member's headroom covers the bond (`ET-BND-001`);
 * a co-signer still to sign answers `ET-MEM-003` (`submit.ts::readVerdict`).
 * An unauthenticated call still gets the bond quote — which is public — but
 * no `ok`, so a caller that skips the credential sees every write it
 * pre-flights read as a failure rather than as a refusal to answer.
 */
export async function checkTx(base: string, signed: SignedTx): Promise<CheckResult> {
    // The pre-flight is a READ that happens to be a POST, and it must carry
    // the viewer credential, signed over POST and over the draft as it goes
    // on the wire: answered anonymously the node returns the public bond
    // quote with no `ok`, and the UI reports ET-UNKNOWN for every action.
    const { res, to, viewer } = await postSealed(
        base,
        "/tx/check",
        signed,
        (wire, to) => credentialFor("POST", "/tx/check", wire, to),
        POOL_POST_TIMEOUT_MS,
    );
    if (!res.ok) throw new Error(`check: ${res.status}`);
    return answerJson<CheckResult>(to, "/tx/check", res, viewer?.opener);
}

/**
 * Fetch a record's inclusion proof and **verify it before returning it**.
 *
 * The verification is the point. A proof the client accepts on the node's say-so
 * is worth exactly what the node's unverified JSON is worth, which is what the
 * inclusion proof
 * exists to fix: this is the one read whose answer a member can keep, hand to
 * an arbitrator who has never run edet, and re-check later against a published
 * root. So a reply that does not verify against the root it arrived with is
 * discarded here rather than surfaced — the node is either buggy or lying, and
 * neither is something to render.
 *
 * `proof: null` therefore means one of three things, all of which the caller
 * should treat as "no evidence": the record is not in that section, the node
 * refused (a proof discloses the whole record, so it needs the same access the
 * record does), or what came back failed to verify.
 *
 * **No screen calls this.** Every figure the wallet shows — capacity and
 * backing included, which are cuts over stake rows no single record proves —
 * is the serving node's word, compared across the declared node set only
 * through the state commitment (`node.ts::pollPeers`), which exposes a
 * diverged replica and not a node that misreports. The copy says exactly that
 * and no more; what the wallet vouches for is what it signs, which it computes
 * itself (`txdigest.ts`), and what it signs UNATTENDED waits for validators
 * holding more than a third of the voting power to sign the figures it
 * decides on (`attest.ts`, `corroborate.ts`).
 */
export async function fetchProof(
    base: string,
    kind: 'member' | 'contract',
    id: number,
): Promise<ProofReply | null> {
    const path = `/proof/${kind}/${id}`;
    const body = await read<Record<string, unknown>>(base, path);
    if (!body || typeof body !== 'object' || body.error !== undefined) return null;
    const app_hash = typeof body.app_hash === 'string' ? body.app_hash : '';
    const height = typeof body.height === 'number' ? body.height : 0;
    const proof = parseProof(body.proof);
    if (!proof || !app_hash || !verifyProof(app_hash, proof)) {
        return { height, app_hash, proof: null };
    }
    return { height, app_hash, proof };
}

/**
 * Poll `GET /tx/outcome/:hash` — the one place a commit-time apply failure
 * (H4) becomes visible, since `submitTx`'s `queued` only reports whether the
 * ingress accepted the transaction, never whether it later stuck.
 *
 * Served over the one transport. An in-app mode reporting `"unknown"`
 * unconditionally because no IPC command existed, so a desktop transaction
 * that committed and was then rejected by `apply` looked exactly like one
 * still in flight.
 */
export const txOutcome = (base: string, hashHex: string) =>
    read<TxOutcomeView>(base, `/tx/outcome/${hashHex}`, undefined, OUTCOME_TIMEOUT_MS);

/** How long a read of an envelope's outcome waits for a node: past it the node
 *  has said nothing, which is silence and no answer. */
export const OUTCOME_TIMEOUT_MS = 5000;

/**
 * `hash` is the key `/tx/outcome/:hash` answers under — the node computes it
 * over the consensus encoding of the signed envelope, which this client does
 * not reproduce — so a caller that wants to learn whether a queued
 * transaction then committed polls it (`submit.ts::watchOutcome`).
 */
export async function submitTx(base: string, signed: SignedTx): Promise<SubmitResult> {
    const { res } = await postSealed(base, "/tx", signed);
    if (!res.ok) throw new Error(`submit: ${res.status}`);
    return res.json();
}
