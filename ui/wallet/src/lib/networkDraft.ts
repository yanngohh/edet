/**
 * **The network declaration as the member is still editing it.**
 *
 * The four stores that declare a network (`node.ts`: `networkId`,
 * `customNodeUrl`, `customChainId`, `customValidatorSet`) persist on
 * subscription, and `activeBase.subscribe → refresh()` reads the nodes they
 * name at once. A field bound straight to them, or a network code scanned
 * straight into them, therefore re-pointed every read, every mark and every
 * submission the moment it changed, under a hint that said nothing was
 * submitted — a seller's "scan this to update your node list" was an attacker's
 * node list in force. So the screens edit a DRAFT, and the draft reaches the
 * stores only on an explicit Continue or Apply (`applyNetworkDraft`).
 *
 * Moving the declaration of a device that holds an identity is an act that
 * outlives the session: it decides which nodes answer, which validators vouch
 * (the fingerprint) and which chain every signature binds to. It is behind a
 * fresh proof (`reauth.ts`), and a change of chain, or of the validators
 * under one chain, is said on its own before it is asked (`Settings.svelte`).
 */
import { get } from 'svelte/store';

import { keyring } from './actors';
import { customChainId, customNodeUrl, customValidatorSet, networkId } from './node';
import { declaredChainId, declaredSetAnchor, resolveNodes, splitUrls, type NetworkCode } from './networks';
import { requireProof } from './reauth';

export interface NetworkDraft {
    id: string;
    /** The `custom` node URLs as the field shows them, one per line. */
    nodes: string;
    chainId: string;
    validatorSet: string;
}

/** The declaration in force, as a draft to edit. */
export function currentDraft(): NetworkDraft {
    return {
        id: get(networkId),
        nodes: get(customNodeUrl),
        chainId: get(customChainId),
        validatorSet: get(customValidatorSet),
    };
}

/** A scanned network code, filled into the draft: the custom entry with the
 *  three fields it carries. Nothing is written. */
export function fillFromCode(draft: NetworkDraft, code: NetworkCode): NetworkDraft {
    return { ...draft, id: 'custom', nodes: code.nodes.join('\n'), chainId: code.chainId, validatorSet: code.validatorSet };
}

/** What the draft declares, resolved as the stores would resolve it. */
function declared(d: NetworkDraft): { nodes: string[]; chain: string | null; anchor: string | null } {
    return {
        nodes: resolveNodes(d.id, d.nodes),
        chain: declaredChainId(d.id, d.chainId),
        anchor: declaredSetAnchor(d.id, d.validatorSet),
    };
}

/** The chain the draft binds signatures to, and the one in force. */
export function chainMove(d: NetworkDraft): { from: string | null; to: string | null } {
    return { from: declaredChainId(get(networkId), get(customChainId)), to: declared(d).chain };
}

/**
 * **A draft that keeps the chain and changes the validators**: the chain id
 * in force and the draft's are one, and the draft declares another set
 * fingerprint than the one in force. `chainMove` cannot say it, since the
 * chain id is the same; and what the member signs under the new set is valid
 * wherever that chain id runs, on the ledger those validators keep as on the
 * one this device follows, so it is said before it is applied
 * (`Settings.svelte`, `NetworkChoiceStep.svelte`). `null` where the chain
 * moves (said by `chainMove`), where either side declares no set, or where the
 * set is the same.
 */
export function setMove(d: NetworkDraft): { chain: string; from: string; to: string } | null {
    const now = declared(currentDraft());
    const next = declared(d);
    if (now.chain === null || now.chain !== next.chain || now.anchor === null || next.anchor === null) return null;
    return now.anchor === next.anchor ? null : { chain: now.chain, from: now.anchor, to: next.anchor };
}

/** Would applying the draft change what this device declares? */
export function draftChanges(d: NetworkDraft): boolean {
    const now = declared(currentDraft());
    const next = declared(d);
    return (
        d.id !== get(networkId) ||
        next.chain !== now.chain ||
        next.anchor !== now.anchor ||
        next.nodes.join('\n') !== now.nodes.join('\n')
    );
}

/** Does this device hold an identity a moved declaration would carry along? */
function holdsIdentity(): boolean {
    return Object.keys(get(keyring)).length > 0;
}

/** Does applying `d` need a fresh proof first? */
export function draftNeedsProof(d: NetworkDraft): boolean {
    return draftChanges(d) && holdsIdentity();
}

/**
 * **Write the draft into the declaration.** Behind a fresh proof wherever it
 * changes something and this device holds an identity (`ProofRequired`
 * otherwise); before the first key, choosing a network is the step itself.
 */
export function applyNetworkDraft(d: NetworkDraft): void {
    if (draftNeedsProof(d)) requireProof('network');
    networkId.set(d.id);
    customNodeUrl.set(splitUrls(d.nodes).join('\n'));
    customChainId.set(d.chainId.trim());
    customValidatorSet.set(d.validatorSet.trim());
}
