/**
 * Multi-party transactions collecting signatures on the node: the pending lists, and signing or
 * declining an entry.
 */

// Type-only: erased at compile time, so this does not create a runtime
// import cycle with viewer.ts.
import type { KeyProof } from "../viewer";
import type { Key, Party } from "./party";
import { POOL_POST_TIMEOUT_MS, postSealed, proofCredential, read } from "./transport";
import type { PendingView } from "./views";

// ------------------------------------------------------ pending proposals ---

export const pendingList = (base: string, member: number) =>
    read<PendingView>(base, `/pending/${member}`);

/**
 * The same queue for a device the ledger cannot name yet: a key whose first
 * trade is still waiting on this device's signature.
 *
 * A separate call rather than a parameter, because it authenticates
 * differently — there is no member id to compare against, so possession of
 * THIS key is the whole of the authorisation, and the node's `ViewerParty`
 * exists for exactly this one read.
 */
export function pendingListByKey(base: string, keyHex: string, proof: KeyProof): Promise<PendingView> {
    // Here the needle and the caller are the SAME key, which is the whole
    // shape of this read: there is no id to compare against, so proving
    // possession of the key IS the authorisation.
    return read<PendingView>(base, `/pending/key/${keyHex}`, proofCredential(proof));
}

/**
 * A member's signed invitation to be bought from
 * (`serve/pending.rs::Invite`): what lets a key with no account open its
 * own first purchase in the pool, charged to the inviting member.
 */
export interface InviteWire {
    key: Key;
    not_after_secs: number;
    nonce: number[];
    signature: number[];
}

export interface PendingSignReq {
    tx: Record<string, unknown>;
    /** Fixed by the initiator, reused byte-for-byte by every co-signer
     *  — see `PendingEntryView`'s doc comment. */
    nonce: number[];
    not_after_epoch: number;
    required: Party[];
    min_sigs: number;
    signer: Key;
    signature: number[];
    /** Carried only by a key with no account opening its own purchase. */
    invite?: InviteWire;
}

export async function pendingSign(
    base: string,
    req: PendingSignReq,
): Promise<{ ok: boolean; completed?: boolean; queued?: boolean; refused?: string; hash?: string | null; error?: string }> {
    const { res } = await postSealed(base, "/pending/sign", req, undefined, POOL_POST_TIMEOUT_MS);
    if (!res.ok) throw new Error(`pending/sign: ${res.status}`);
    return res.json();
}

export async function pendingDecline(
    base: string,
    req: { digest: string; signer: Key; signature: number[] },
): Promise<{ ok: boolean }> {
    const { res } = await postSealed(base, "/pending/decline", req, undefined, POOL_POST_TIMEOUT_MS);
    if (!res.ok) throw new Error(`pending/decline: ${res.status}`);
    return res.json();
}
