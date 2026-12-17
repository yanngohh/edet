/**
 * Parties to a trade (an account, or the key of one the trade seats) and the helpers that build
 * and compare them, with the nonce header every read carries.
 */

import { NONCE_HEADER, freshNonce } from "../attest";
import { bytesToHex } from "../crypto";

/**
 * **Every read asks to be signed** (`lib/attest.ts`). Not because the wallet
 * checks every answer, but so a node cannot tell the reads that are checked
 * from the ones that fill a screen: asked only when checked, a lying node
 * would forge what the member sees and sign the truth for whoever asks.
 *
 * The nonce is kept beside the header, since an answer that will not open is
 * judged by whether a validator signed it (`answerBody`).
 */
export function nonceHeader(): { nonce: Uint8Array; headers: Record<string, string> } {
    const nonce = freshNonce();
    return { nonce, headers: { [NONCE_HEADER]: bytesToHex(nonce) } };
}

export type Key = number[]; // 32 bytes

/**
 * A party to a trade: an account that already exists, or the key of one that
 * comes into existence with the trade itself.
 *
 * Mirrors `crates/state/src/types.rs::Party`. There is no create-account
 * transition: a row is seated by the first bonded trade that
 * names it, so naming a KEY is the deliberate statement "this is a new account
 * if it is not one already" — which is exactly the case `/whois` answers
 * `null` for. Everywhere else, name the id: a member's keys move under
 * rotation and their id never does.
 */
export type Party = { Member: number } | { Key: Key };

export const asMember = (id: number): Party => ({ Member: id });
export const asKey = (key: Key): Party => ({ Key: key });
export const partyMember = (p: Party): number | null => ("Member" in p ? p.Member : null);
export const partyKeyHex = (p: Party): string | null =>
    "Key" in p ? p.Key.map((b) => b.toString(16).padStart(2, "0")).join("") : null;
export const samePartyAs = (a: Party, b: Party): boolean => JSON.stringify(a) === JSON.stringify(b);
