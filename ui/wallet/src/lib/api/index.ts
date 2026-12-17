/**
 * Client for the edet node: HTTP to whichever node the member selected
 * (`lib/networks.ts`), in the browser and in the desktop/mobile app alike.
 *
 * There is one transport. A second would exist only if the app embedded a node and read it
 * over Tauri IPC. Two transports meant two credential shapes, two sets of
 * handlers and two chances for one of them to drift into being the lenient
 * one; the app is a client of a node it does not run now, so there is one.
 *
 * Every write goes through `submitChecked`: the transaction is first dry-run
 * against current state (`/tx/check`), so protocol rejections surface with
 * their `ET-*` code *before* anything is queued — commit-time apply failures
 * are silent from the client's point of view.
 */

export { asKey, asMember, partyKeyHex, partyMember, samePartyAs } from "./party";
export type { Key, Party } from "./party";
export type * from "./views";
export { NotAttestedError, POOL_POST_TIMEOUT_MS, answerBody, attestedNodeKey, configureAttestation, configureClearPolicy, configureViewer, isTauri, noteAttestation, onSealedFault, onSubmittedElsewhere, poolDeadlinesMissed, proofCredential, readElsewhere, sealTargetHex, sealedBody } from "./transport";
export type { ClearPolicy } from "./transport";
export * from "./reads";
export * from "./corridors";
export * from "./pending";
export * from "./signing";
export * from "./builders";
