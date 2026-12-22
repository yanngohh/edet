/**
 * The node connection: one store that polls the selected network's node and
 * exposes every view the sections render from.
 *
 * One instance, one network, one identity — like production. The network is
 * chosen by the member (`lib/networks.ts`), or pinned by the launcher via
 * `EDET_NODE` (`just dev` binds each UI instance to its own node). There is
 * still no in-app IDENTITY switching: to be another user, run another
 * instance, whose isolated origin keeps its vault apart.
 *
 * The app embeds no node and reads none over IPC, which is why this
 * file had an `inTauri` branch in every binding. It is a client of a node it
 * does not run now, on every host.
 */

import { derived, get, writable } from 'svelte/store';

import * as api from './api';
import { adoptPendingSecret, chooseActor, currentActorId, heldSecret, pendingIdentity } from './actors';
import { addressOfKey } from './invite';
import { evidenceSend, sendsNewestFirst, type MySend } from './corridor';
import { budgeted, isBudgetRefusal, optional } from './budget';
import { setMemberKeyCheck } from './memberKeys';
import { configureNodeKeys, keyProof, memberCredential, viewerChain, viewerChainFor } from './viewer';
import { nameChain } from './names';
import { bytesToHex, derivePublicKey } from './crypto';
import { lsGet, lsSet } from '../common/safeStorage';
import { DEFAULT_NETWORK, declaredChainId, declaredSetAnchor, networkById, resolveNodes, splitUrls } from './networks';
import {
    confirmedRead,
    coveredPower,
    followSet,
    knownSet,
    READ_TIMEOUT_MS,
    recheckValidators,
    SET_MAX_AGE_MS,
    UnansweredRead,
    usableSet,
    vouchedGet,
    type VouchedAnswer,
} from './vouch';
import { parseAttestation, verifyAttestation } from './attest';
import { compareRoots, remember, type RootsVerdict } from './roots';

/** Node URL injected by the launcher (per-instance binding). */
const envNode: string | undefined = (import.meta as any).env?.EDET_NODE || undefined;

/** True when the node binding comes from the launcher and is not editable. */
export const nodeUrlLocked = !!envNode;

/**
 * Which network this device acts in. Persisted, because it is not a view
 * preference: it decides which ledger the member's standing lives on, and
 * founding is irreversible — so it is asked once, before the key exists, and
 * changed only deliberately.
 */
export const networkId = writable<string>(envNode ? 'custom' : (lsGet('edet-network') ?? DEFAULT_NETWORK));
/** The URLs behind the `custom` entry (a set, see `networks.ts::splitUrls`);
 *  ignored by every named network. One per line, as the field shows them: a
 *  list saved space-separated by an earlier version is read back that way. */
export const customNodeUrl = writable<string>(splitUrls(envNode ?? lsGet('edet-node') ?? '').join('\n'));

/** Chain id injected by the launcher beside `EDET_NODE`. */
const envChain: string | undefined = (import.meta as any).env?.EDET_CHAIN || undefined;

/**
 * The chain id behind the `custom` entry — typed by the member, from whoever
 * runs the network, and never read off the node: a node that names the chain
 * chooses which ledger a signature is valid on (`submit.ts::signingChainId`
 * refuses to sign while this is empty). Ignored by every named network, which
 * declares its own in `networks.ts`.
 */
export const customChainId = writable<string>(envChain ?? lsGet('edet-chain') ?? '');

/** Validator-set fingerprint injected by the launcher beside `EDET_CHAIN`. */
const envValset: string | undefined = (import.meta as any).env?.EDET_VALSET || undefined;

/**
 * The validator-set fingerprint behind the `custom` entry — typed by the
 * member beside the chain id, or carried by a member's pay QR, and never read
 * off the node (`networks.ts::declaredSetAnchor`): the set decides whose
 * signature counts, so a node that named it would choose who vouches for it.
 */
export const customValidatorSet = writable<string>(envValset ?? lsGet('edet-valset-anchor') ?? '');

networkId.subscribe((v) => {
    if (!nodeUrlLocked) lsSet('edet-network', v);
});
customNodeUrl.subscribe((v) => {
    if (!nodeUrlLocked) lsSet('edet-node', v);
});
customChainId.subscribe((v) => {
    if (!nodeUrlLocked) lsSet('edet-chain', v);
});
customValidatorSet.subscribe((v) => {
    if (!nodeUrlLocked) lsSet('edet-valset-anchor', v);
});

/**
 * Every node of the selected network: the first is read from, the rest are
 * what its answers are compared against. See `lib/networks.ts` for why this
 * is a set and why it is declared there rather than taken from the node.
 */
export const networkNodes = derived([networkId, customNodeUrl], ([$id, $url]) => resolveNodes($id, $url));

/**
 * Declared nodes this device has stopped reading from, with when and why: a
 * node whose answer, round after round, was not what more than a third of the
 * voting power signed (`confirm.ts`). Kept across restarts, because a node
 * that misreported yesterday has earned nothing since; the member reads from
 * one again by hand, on Network status.
 */
export interface Distrusted {
    url: string;
    at: number;
    path: string;
}
function loadDistrusted(): Distrusted[] {
    try {
        const v = JSON.parse(lsGet('edet-distrusted-nodes') ?? '[]');
        return Array.isArray(v) ? v.filter((d) => typeof d?.url === 'string') : [];
    } catch {
        return [];
    }
}
export const distrustedNodes = writable<Distrusted[]>(loadDistrusted());
distrustedNodes.subscribe((v) => lsSet('edet-distrusted-nodes', JSON.stringify(v)));

/**
 * A mismatch is a STRIKE, not a verdict: a node is stopped only when it has
 * answered wrongly `STRIKES` times, at least `STRIKE_GAP_MS` apart — a
 * disagreement that outlives every block interval by an order of magnitude.
 * Shared by the two ways a node answers wrongly: figures the validators did
 * not sign (`confirm.ts`), and an answer this device cannot open (`strike`).
 */
export const STRIKES = 3;
export const STRIKE_GAP_MS = 10_000;
const sealedStrikes = new Map<string, { count: number; at: number }>();

/**
 * Count one answer from `url` that no honest node sends this device — an
 * envelope to a key it does not hold, one that does not open, a signed read
 * answered in the clear (`api/transport.ts::answerBody`) — and say whether this one is
 * the strike that calls the node contradicted. Strikes closer together than
 * `STRIKE_GAP_MS` count once, so one bad poll is not three.
 */
export function strike(url: string, now = Date.now()): boolean {
    const prior = sealedStrikes.get(url);
    const count = prior ? (now - prior.at >= STRIKE_GAP_MS ? prior.count + 1 : prior.count) : 1;
    sealedStrikes.set(url, { count, at: prior && count === prior.count ? prior.at : now });
    if (count < STRIKES) return false;
    sealedStrikes.delete(url);
    return true;
}

/**
 * **An answer that will not open, from a node no validator vouched for here,
 * is a TRANSPORT fault**: anybody on a plain-HTTP path can drop the sealing
 * header or re-address an envelope, so it says nothing about the node, and
 * counting it toward `distrust` would let them strike an honest node off this
 * device for good. Such a node is SIDELINED instead: read from no more for
 * this session, for a backoff that doubles with each fault at least
 * `STRIKE_GAP_MS` apart (from `SIDELINE_FIRST_MS` to `SIDELINE_MAX_MS`) and
 * expires on its own; never persisted, and forgotten after a quiet
 * `SIDELINE_MAX_MS`.
 */
export const SIDELINE_FIRST_MS = 30_000;
export const SIDELINE_MAX_MS = 10 * 60_000;
/** Sidelined URLs and until when, in milliseconds. Session only. */
export const sidelinedNodes = writable<Record<string, number>>({});
const sidelineFaults = new Map<string, { count: number; at: number }>();
const sidelineTimers = new Map<string, ReturnType<typeof setTimeout>>();

/** Drop sidelinings that have run out by `now`. */
export function pruneSidelined(now = Date.now()): void {
    const held = get(sidelinedNodes);
    const live = Object.fromEntries(Object.entries(held).filter(([, until]) => until > now));
    if (Object.keys(live).length !== Object.keys(held).length) sidelinedNodes.set(live);
}

/** Sideline `url` after a transport fault; returns how long for. */
export function sideline(url: string, now = Date.now()): number {
    const prior = sidelineFaults.get(url);
    const fresh = !prior || now < prior.at || now - prior.at >= SIDELINE_MAX_MS;
    const count = fresh ? 1 : now - prior.at >= STRIKE_GAP_MS ? prior.count + 1 : prior.count;
    sidelineFaults.set(url, { count, at: fresh || count !== prior?.count ? now : prior.at });
    const ms = Math.min(SIDELINE_MAX_MS, SIDELINE_FIRST_MS * 2 ** (count - 1));
    sidelinedNodes.update((held) => ({ ...held, [url]: Math.max(held[url] ?? 0, now + ms) }));
    const running = sidelineTimers.get(url);
    if (running) clearTimeout(running);
    sidelineTimers.set(
        url,
        setTimeout(() => {
            sidelineTimers.delete(url);
            pruneSidelined();
        }, ms),
    );
    return ms;
}

/**
 * **What an answer that will not open costs its node** (`api/transport.ts::answerBody`):
 * attested by a key of the known set, a strike, and the strike that calls it
 * contradicted stops this device reading from it (`distrusted`, persisted);
 * unattested, a transport fault that sidelines it for the session and is
 * never counted toward `distrust`.
 */
export function answerFault(url: string, path: string, attested: boolean, now = Date.now()): 'sidelined' | 'struck' | 'distrusted' {
    if (!attested) {
        sideline(url, now);
        return 'sidelined';
    }
    if (!strike(url, now)) return 'struck';
    return distrust(url, path, now) ? 'distrusted' : 'struck';
}

/** Test hook: no node sidelined, and no fault remembered. */
export function resetSidelineForTests(): void {
    for (const t of sidelineTimers.values()) clearTimeout(t);
    sidelineTimers.clear();
    sidelineFaults.clear();
    sidelinedNodes.set({});
}

/** Stop reading from `url`; true when it was not already distrusted. */
export function distrust(url: string, path: string, now = Date.now()): boolean {
    if (get(distrustedNodes).some((d) => d.url === url)) return false;
    distrustedNodes.update((list) => [...list, { url, at: now, path }]);
    return true;
}
/** Read from `url` again. */
export function trustAgain(url: string): void {
    distrustedNodes.update((list) => list.filter((d) => d.url !== url));
}

/**
 * **A declared node that did not answer** (`vouch.ts::UnansweredRead`): its
 * `/network` read brought nothing back in time, or an error status in place
 * of an answer. That is not a fault of anything it said — it said nothing —
 * so it is neither struck nor distrusted, and nothing of it is persisted.
 * While another declared node of the network answers, reads go there
 * (`refreshNow`); the node is read from again once it has answered every
 * peers' round (`peersRound`) for its hold, `SILENT_HOLD_FIRST_MS`, doubled
 * each time it falls silent again within `SIDELINE_MAX_MS` of the last time,
 * up to that: a node that answers and drops by turns is not read from at
 * every other poll. A network of one node never marks it.
 */
export const SILENT_HOLD_FIRST_MS = 10_000;
/** The silent URLs, in no order. Session only. */
export const silentNodes = writable<string[]>([]);
/** Per silent URL: how long it must answer, and since when it has, without a miss. */
const silence = new Map<string, { hold: number; answering: number | null }>();
/** When each URL last fell silent, and how many times running. */
const silenceEpisodes = new Map<string, { count: number; at: number }>();

/** Mark `url` silent at `now`, or restart its answering run where it already is. */
function fallSilent(url: string, now = Date.now()): void {
    const held = silence.get(url);
    if (held) {
        held.answering = null;
        return;
    }
    const prior = silenceEpisodes.get(url);
    const count = prior && now >= prior.at && now - prior.at < SIDELINE_MAX_MS ? prior.count + 1 : 1;
    silenceEpisodes.set(url, { count, at: now });
    silence.set(url, { hold: Math.min(SIDELINE_MAX_MS, SILENT_HOLD_FIRST_MS * 2 ** (count - 1)), answering: null });
    silentNodes.update((list) => [...list, url]);
}

/** `url` answered at `now`; `at once` clears its mark without waiting out the hold. */
function heard(url: string, now = Date.now(), atOnce = false): void {
    const held = silence.get(url);
    if (!held) return;
    held.answering ??= now;
    if (atOnce || now - held.answering >= held.hold) {
        silence.delete(url);
        silentNodes.update((list) => list.filter((u) => u !== url));
    }
}

/** Test hook: no node silent, and no silence remembered. */
export function resetSilenceForTests(): void {
    silence.clear();
    silenceEpisodes.clear();
    silentNodes.set([]);
}

/** The declared nodes this device reads from at all: neither distrusted nor sidelined. */
function readableNodes(now = Date.now()): string[] {
    const out = new Set(get(distrustedNodes).map((d) => d.url));
    const aside = get(sidelinedNodes);
    return get(networkNodes).filter((u) => !out.has(u) && !((aside[u] ?? 0) > now));
}

/**
 * The node reads go to: the first declared node this device has not stopped
 * reading from and that has not fallen silent — or, when every one it reads
 * from is silent, the first of those, and when it has stopped reading from
 * every one, the first, since reading nothing helps nobody and every mark
 * then says what it is worth. Empty until a network with a node is selected,
 * which the poll treats exactly as an unreachable node. Sends go where reads
 * go.
 */
export const activeBase = derived([networkNodes, distrustedNodes, sidelinedNodes, silentNodes], ([$nodes, $out, $aside, $silent]) => {
    const now = Date.now();
    const out = new Set([...$out.map((d) => d.url), ...Object.entries($aside).filter(([, until]) => until > now).map(([url]) => url)]);
    const readable = $nodes.filter((u) => !out.has(u));
    return readable.find((u) => !$silent.includes(u)) ?? readable[0] ?? $nodes[0] ?? '';
});


// ---------------------------------------------------- authenticated reads ----
// Every read the screen makes is signed by the acting member, per request
// (`lib/viewer.ts`): there is nothing to mint at unlock, nothing to drop at an
// actor or node change, and nothing that expires. The signer reads the actor
// at the moment of the read, so a since-abandoned actor never signs one; with
// no secret held or no chain confirmed it signs nothing and the read is
// anonymous.
api.configureViewer((method, path, body, base) => {
    const id = get(currentActorId);
    return id === null ? undefined : memberCredential(id, method, path, body, base);
});
// A credential is signed for the node it goes to, by the consensus key that
// attested this device's last read from that URL (`viewer.ts`).
configureNodeKeys((base, chain) => api.attestedNodeKey(base, chain));

/**
 * **Whether a key this device counts attested a plain read** that will not
 * open (`api/transport.ts::answerBody`): a valid attestation over the read's nonce and
 * the bytes that arrived, by a key of the usable known set — and, where a key
 * of it already attested from that URL, by that key, so a fault relayed from
 * some other validator's node is not pinned on this URL. Only then is the
 * fault the node's own.
 */
api.configureAttestation((base, path, nonce, raw, header) => {
    const chain = get(viewerChain);
    const att = parseAttestation(header);
    if (!chain || !att) return false;
    if (!(usableSet(chain)?.set.some((m) => m.key === att.key) ?? false)) return false;
    const held = api.sealTargetHex(base);
    if (held !== null && held !== att.key) return false;
    return verifyAttestation(chain, 'GET', path, nonce, raw, att);
});

/**
 * Does this network expect a validator set, as far as this device can tell?
 * A fingerprint is declared for it, or the member runs its node; a `custom`
 * network typed with no fingerprint has none, and nothing on it can confirm
 * anything.
 */
function setExpected(): boolean {
    return declaredSetAnchor(get(networkId), get(customValidatorSet)) !== null || !!networkById(get(networkId))?.trustsOwnNode || nodeUrlLocked;
}

/**
 * **A submission is not posted in the clear to a declared node of a network
 * with a validator set** (`api/transport.ts::ClearPolicy`): while a usable known set
 * stands, and in a fresh wallet's first seconds before the round that adopts
 * one, a URL no key of the set has attested from is first asked for one round
 * (`pollPeers`, which seeds the targets), and refused if that does not do it.
 * A stale set, or a network with none, refuses nothing: a URL a key of the known
 * set attested from, a stale one's included (the round seeds those too), is
 * still sealed to it, and any other posts in the clear as before. **A declared node that never attests** — a
 * follower, which holds no validator's key — **is not the end of it**: the
 * submission goes sealed to another declared node a key of the set has
 * attested from (`fallback`, `submittableElsewhere`), one this device still
 * reads from, and is refused only where none has.
 */
api.configureClearPolicy({
    refuses: (base) => {
        if (!get(networkNodes).includes(base)) return false;
        const chain = declaredChainId(get(networkId), get(customChainId));
        if (!chain) return false;
        if (usableSet(chain)) return true;
        const known = get(knownSet);
        return setExpected() && (!known || known.chain !== chain);
    },
    attest: async () => {
        await pollPeers();
    },
    fallback: (base) => submittableElsewhere(base),
});

/**
 * **Another declared node a submission refused at `base` may go to**: the
 * first of the network's nodes, in declared order, that a key of the set has
 * attested from (`api.sealTargetHex`), that this device has neither
 * distrusted nor sidelined, and that has not fallen silent; null where none
 * has.
 */
export function submittableElsewhere(base: string, now = Date.now()): string | null {
    const silent = get(silentNodes);
    return readableNodes(now).find((url) => url !== base && api.sealTargetHex(url) !== null && !silent.includes(url)) ?? null;
}

// ----------------------------------------------------------------- views ----

/** Read-only federation telemetry: this node's peers and their heads. */
export interface ClusterNode {
    url: string;
    index: number;
    height: number | null;
    hash: string;
    epoch: number | null;
    /** The lowest height the node still holds (`history_floor`), or null
     *  where it does not say. */
    floor: number | null;
    up: boolean;
    self: boolean;
}

export const clusterNodes = writable<ClusterNode[]>([]);
/**
 * Whether the declared nodes agree, judged at the heights they have BOTH
 * reported (`lib/roots.ts`): every block changes the commitment, so two
 * answers a beat apart differ while the nodes agree perfectly.
 */
export const federation = writable<RootsVerdict>({ verdict: 'pending', height: null, nodes: 0 });
/**
 * How much of the known set's voting power the declared nodes answered for
 * this poll: the power of the distinct set keys that signed a `/network`.
 * Confirming anything takes MORE than a third, so a declaration whose nodes
 * belong to too few validators confirms nothing, ever — and without this the
 * only sign of it is every mark reading "not confirmed". `null` with no set.
 */
export const declaredPower = writable<{ covered: number; total: number } | null>(null);

/**
 * Why nothing this device shows can be confirmed at present, when the cause
 * is standing and the device's own — not the validators' — so a mark reading
 * "not confirmed" beside every figure can say it (`ConfirmMark`), while the
 * explanation and the way out are said once (`NetworkTrust`). `noSet`: no
 * validator set is declared for the chain this device signs for; `staleSet`:
 * nobody re-confirmed the set for `SET_MAX_AGE_MS`; `lowPower`: the declared
 * nodes answer for a third of the voting power or less, so no quorum can ever
 * form. `null`: nothing standing, so an unconfirmed figure is a passing one
 * (a node behind, a silent round) or a figure the screen does not have yet.
 */
export type UnconfirmedCause = 'noSet' | 'staleSet' | 'lowPower';
export const unconfirmedCause = derived(
    [knownSet, viewerChain, declaredPower],
    ([$set, $chain, $power]): UnconfirmedCause | null => {
        if (!$set || !$chain || $set.chain !== $chain) return 'noSet';
        if (Date.now() - $set.confirmedAt > SET_MAX_AGE_MS) return 'staleSet';
        if ($power && $power.total > 0 && $power.covered * 3 <= $power.total) return 'lowPower';
        return null;
    },
);
/** Each declared node's recent `(height, commitment)` answers, by URL. */
const rootHistory = new Map<string, Map<number, string>>();
export const networkView = writable<api.NetworkView | null>(null);
// The chain whose local names are in view (`names.ts`): the declared id, else
// the node's word, else none yet.
derived([networkId, customChainId, networkView], ([$id, $custom, $net]) => declaredChainId($id, $custom) ?? $net?.chain_id ?? '').subscribe(
    (chain) => nameChain.set(chain),
);
export const membersList = writable<api.MemberSummary[]>([]);

// **Whose key a held slot is, by the ledger** (`actors.ts::heldSecret`): the
// member's keys where this reader is shown them (a key a rotation retired is
// not among them, and signs nothing); else the addresses, which are fixed when
// a row is seated from the key it was seated with on this chain
// (`invite.ts::addressOfKey`). The key's own address on this row says it is
// the row's; on ANOTHER row it says the key is that account's and not this
// one's. Any other address says nothing: a rotation keeps the address and
// moves the key, so a current key that derives no address may still be the
// row's, and a read that held it back would never be signed again. A row the
// list does not carry says nothing.
setMemberKeyCheck((id, publicKeyHex) => {
    const rows = get(membersList);
    const row = rows.find((m) => m.id === id);
    if (!row) return null;
    const pub = publicKeyHex.toLowerCase();
    if (row.keys && row.keys.length > 0) return row.keys.some((k) => k.toLowerCase() === pub);
    const chain = get(networkView)?.chain_id;
    if (!row.address || !chain) return null;
    const own = addressOfKey(chain, pub);
    if (own === row.address.toLowerCase()) return true;
    return rows.some((m) => m.id !== id && m.address?.toLowerCase() === own) ? false : null;
});
export const contractsList = writable<api.ContractView[]>([]);
/**
 * What this node left out of the two lists above, per path, or `null` where it
 * left nothing out.
 *
 * A node serves at most `MAX_VIEW_ITEMS` rows and SAYS so; a list that showed
 * five hundred of nine hundred without saying so would be a wrong promise, and
 * the member would have no way to tell an absent counterparty from one this
 * node did not send.
 */
export const listTruncation = writable<Record<string, api.Truncation | null>>({});
export const myMember = writable<api.MemberDetail | null>(null);
/**
 * True once the node answered that this device's member is not on the ledger
 * (`{"error":"unknown member"}`), the one answer that means it: a read the node
 * refused for another reason, or did not answer, keeps the last reading and
 * never says the member is gone.
 */
export const memberMissing = writable(false);
export const proposalsView = writable<api.ProposalsView | null>(null);
/**
 * The corridors this ledger holds (`GET /corridors`, public), or `null` until
 * the first read of them answered. A node that predates corridors answers
 * none, and that is an empty list: no corridor to pay through.
 */
export const corridorsList = writable<api.CorridorView[] | null>(null);
/** This member's sends across the corridors, newest first (`corridor.ts::MySend`). */
export const mySends = writable<MySend[]>([]);
export const paramsView = writable<api.ParamsView | null>(null);
export const pendingView = writable<api.PendingView | null>(null);
/**
 * **Since when the stores the acceptance rule decides on reflect the
 * ledger**, in milliseconds; 0 before the first poll. Anything the ledger had
 * committed by then is in `membersList` and `myMember`, the buyer's row and
 * the member's own book: the rule reads it to know when a purchase it signed
 * is reflected in what it decides on (`autosign.ts::settleGrants`). A refresh
 * reads a view only where it can have changed (`pollActive`), so this is the
 * start of the poll for a view read at the marker the node serves now, and
 * the start of the poll that read it for one a floor still holds at an older
 * marker. Set before `pendingView`, whose update is what starts the rule's
 * sweep.
 */
export const readingStartedAt = writable<number>(0);

/** True once the first successful poll has landed. */
export const firstLoadDone = writable(false);

/** False after two consecutive polls in which no declared node answered. */
export const nodeUp = writable(true);
let failStreak = 0;

/** A poll read nothing: the first only counts, the second says offline. */
function pollFailed(): void {
    failStreak += 1;
    if (failStreak >= 2) nodeUp.set(false);
}

/** Signature requests awaiting the current actor. */
export const pendingCount = derived(pendingView, ($p) => $p?.awaiting_me?.length ?? 0);

/** Primary on-ledger public key (hex) per member — the claimed-signer set
 *  for dry-run checks of multi-party transactions. A row with no `keys` (the
 *  list read by a key with no account yet) names nobody: absent, not a throw
 *  that stops the poll that would notice the seat land. */
export const memberKeyOf = derived(membersList, ($members) => {
    const map = new Map<number, string>();
    for (const m of $members) if (m.keys?.[0]) map.set(m.id, m.keys[0]);
    return (id: number): string | null => map.get(id) ?? null;
});

/**
 * Ask every node of this network the same question, so their answers can be
 * compared. `NetworkStatus` renders the state commitments side by side and a
 * disagreement is the point of the screen.
 *
 * **The peer list comes from `lib/networks.ts`, never from the node.** It used
 * to come from `NetworkView.peers` — from the node being checked — which made
 * the comparison circular: a node that lies can name its own confederates, or
 * name none and be checked against nothing. That was sound telemetry while
 * the app read a node it ran itself; it is not a check on a stranger's node,
 * and a stranger's node is what this client reads now.
 *
 * `own` is the reading node's answer the poll already read (`pollActive`),
 * checked against the chain this round counts with, and not asked again. One
 * round at a time: a poll that finds one in flight leaves it to land, and a
 * caller that must wait for one (`configureClearPolicy`) waits for that one.
 */
let peerRound: Promise<void> | null = null;
function pollPeers(own?: { url: string; answer: VouchedAnswer<api.NetworkView> }): Promise<void> {
    peerRound ??= peersRound(own).finally(() => {
        peerRound = null;
    });
    return peerRound;
}

async function peersRound(own?: { url: string; answer: VouchedAnswer<api.NetworkView> }): Promise<void> {
    const urls = get(networkNodes);
    if (urls.length === 0) {
        clusterNodes.set([]);
        rootHistory.clear();
        federation.set({ verdict: 'pending', height: null, nodes: 0 });
        declaredPower.set(null);
        return;
    }
    const base = get(activeBase);
    const chain = get(viewerChain);
    // Every node's `/network`, VOUCHED: the same answers feed the commitment
    // comparison below and the validator set the wallet counts signatures
    // with (`vouch.ts::followSet`).
    const answers = await Promise.all(
        urls.map(async (url): Promise<VouchedAnswer<api.NetworkView> | null> => {
            if (own && own.url === url) return own.answer;
            try {
                return await vouchedGet<api.NetworkView>(url, '/network', chain);
            } catch {
                return null;
            }
        }),
    );
    const nodes = urls.map((url, i): ClusterNode => {
        const n = answers[i]?.body;
        return n
            ? {
                  url,
                  index: n.index ?? i,
                  height: n.height,
                  hash: n.state_hash,
                  epoch: n.epoch,
                  floor: typeof n.history_floor === 'number' ? n.history_floor : null,
                  up: true,
                  self: url === base,
              }
            : { url, index: i, height: null, hash: '', epoch: null, floor: null, up: false, self: url === base };
    });
    const known = followSet(
        chain,
        answers.filter((a): a is VouchedAnswer => a !== null),
        declaredSetAnchor(get(networkId), get(customValidatorSet)),
        !!networkById(get(networkId))?.trustsOwnNode || nodeUrlLocked,
    );
    if (known) {
        declaredPower.set(coveredPower(known.set, answers));
        // **The round that adopts a set seeds what submissions are sealed
        // to**: each answer was read before the set was known here, so
        // `vouchedGet` counted none of them, and a fresh wallet would post in
        // the clear until the next round came round.
        urls.forEach((url, i) => {
            const vouch = answers[i]?.vouch;
            if (vouch && known.set.some((m) => m.key === vouch.key)) api.noteAttestation(url, vouch.key, chain);
        });
    } else {
        declaredPower.set(null);
    }
    clusterNodes.set(nodes);
    // A silent node is read from again once it has answered every round for
    // its hold; a round it misses starts its run again.
    const now = Date.now();
    urls.forEach((url, i) => {
        if (answers[i] !== null) heard(url, now);
        else if (silence.has(url)) fallSilent(url, now);
    });
    // A node no longer declared takes its history with it, or a network
    // change would compare the new nodes against the old ones' answers.
    for (const url of [...rootHistory.keys()]) {
        if (!urls.includes(url)) rootHistory.delete(url);
    }
    for (const n of nodes) {
        if (n.up && n.hash && n.height !== null) {
            rootHistory.set(n.url, remember(rootHistory.get(n.url) ?? new Map(), n.height, n.hash));
        }
    }
    federation.set(compareRoots(nodes.filter((n) => n.up).map((n) => rootHistory.get(n.url) ?? new Map())));
}

/**
 * Where each merged pending entry was found, by digest, when it was NOT the
 * reading node: a signature is posted where the other party's already is
 * (`submit.ts::pendingHome`), or it opens a second, unsigned entry beside it.
 */
const pendingSource = new Map<string, string>();
/** The node a pending entry should be signed or declined at. */
export function pendingHome(digest: string): string {
    return pendingSource.get(digest) ?? get(activeBase);
}

/**
 * **The copies of a request the inbox shows once** (`onePerSend`), by the
 * digest of the one it shows: a decline is said to each, at its own node, or
 * the next node's copy takes the declined one's place.
 */
const pendingCopies = new Map<string, api.PendingEntryView[]>();
/** The other nodes' copies of the request the inbox shows as `digest`. */
export function copiesOf(digest: string): api.PendingEntryView[] {
    return pendingCopies.get(digest) ?? [];
}

/** How often the other declared nodes are asked for this member's queue. */
const PENDING_SWEEP_MS = 10_000;
let lastSweep: { at: number; actor: number; views: { url: string; view: api.PendingView }[] } | null = null;

/**
 * **This member's queue, from every declared node.** The pool is not ledger
 * state, so nothing a validator signs can say what should be in it, and the
 * one node a wallet reads can simply leave a request out: the buyer's
 * purchase never reaches the seller, and the seller never learns there was
 * one. Every declared node holds the gossiped pool, so the queue is the UNION
 * by digest — what one node withholds, another shows. An entry a node makes up
 * is harmless: what is signed is the digest this device computes from what it
 * shows (`txdigest.ts`), and an envelope missing its counterparty's real
 * signature never commits. The others are asked every `PENDING_SWEEP_MS`,
 * each with this member's own signed credential and bounded in time.
 */
async function pendingEverywhere(base: string, actor: number): Promise<api.PendingView> {
    const own = await api.pendingList(base, actor);
    if ((own as any)?.error || !Array.isArray((own as any)?.awaiting_me)) return own;
    const silent = get(silentNodes);
    const others = get(networkNodes).filter((u) => u !== base && !silent.includes(u));
    const now = Date.now();
    if (!lastSweep || lastSweep.actor !== actor || now - lastSweep.at >= PENDING_SWEEP_MS) {
        const path = `/pending/${actor}`;
        const views = await Promise.all(
            others.map(async (url) => {
                const credential = memberCredential(actor, 'GET', path, undefined, url);
                if (!credential) return null;
                try {
                    const view = await api.readElsewhere<api.PendingView>(url, path, credential, 3000);
                    return Array.isArray(view?.awaiting_me) && Array.isArray(view?.mine) ? { url, view } : null;
                } catch {
                    return null;
                }
            }),
        );
        lastSweep = { at: now, actor, views: views.filter((v): v is { url: string; view: api.PendingView } => v !== null) };
    }
    return mergePending(own, lastSweep.views);
}

/**
 * The union by digest, the reading node's entries first, and **one request per
 * partner's send**: every node that runs the corridor service opens its own
 * entry for the same send, under its own nonce, so the union holds the same
 * payment once per node (`sameMirror`). Exported for its test.
 */
export function mergePending(own: api.PendingView, others: { url: string; view: api.PendingView }[]): api.PendingView {
    pendingSource.clear();
    pendingCopies.clear();
    const awaiting = new Map(own.awaiting_me.map((e) => [e.digest, e]));
    const mine = new Map(own.mine.map((e) => [e.digest, e]));
    for (const { url, view } of others) {
        for (const e of view.awaiting_me) {
            if (!awaiting.has(e.digest)) {
                awaiting.set(e.digest, e);
                pendingSource.set(e.digest, url);
            }
        }
        for (const e of view.mine) {
            if (!mine.has(e.digest)) {
                mine.set(e.digest, e);
                pendingSource.set(e.digest, url);
            }
        }
    }
    return { awaiting_me: onePerSend([...awaiting.values()]), mine: onePerSend([...mine.values()]) };
}

/**
 * **What a mirror's signature commits to, but its envelope**: the partner, the
 * number, the seller, the term, the rate and the row of that number its
 * evidence carries, field by field as a funded send's row has them (the
 * partner's chain, the sender, the beneficiary, the amount, the day, the
 * status, the route and where a forward came from). Two entries that agree on
 * it are one request opened by two nodes, and either signature pays the same;
 * `null` for anything else, or for evidence this device cannot read, which is
 * never folded.
 */
export function sameMirror(e: api.PendingEntryView): string | null {
    const m = e.tx?.CorridorMirror;
    if (!m || typeof m !== 'object') return null;
    const row = evidenceSend(m.evidence, m.n);
    if (row === null) return null;
    const sent = [row.chain_id, row.sender, row.beneficiary, row.amount_minor, row.day, row.status, row.route ?? [], row.forwarded_from ?? null];
    return JSON.stringify([m.partner, m.n, m.seller, m.maturity_epochs, m.rate_ppb, sent]);
}

/**
 * The first entry of each request, in order, the others kept as its copies
 * (`copiesOf`): a made-up entry that differs in anything the signature commits
 * to is another request and stays beside the honest one, so no node can hide
 * a request behind its own copy.
 */
function onePerSend(entries: api.PendingEntryView[]): api.PendingEntryView[] {
    const shown = new Map<string, string>();
    return entries.filter((e) => {
        const k = sameMirror(e);
        if (k === null) return true;
        const first = shown.get(k);
        if (first === undefined) {
            shown.set(k, e.digest);
            return true;
        }
        pendingCopies.set(first, [...copiesOf(first), e]);
        return false;
    });
}

/**
 * The corridors, and this member's sends across them, read off the poll (at
 * most every `CORRIDORS_FLOOR_MS`, `pollActive`). Soft on failure: a node
 * that does not serve them (one that predates corridors) has none, and a read
 * that fails leaves what the last one said, so no corridor ever stops a poll.
 * One read at a time: `false` where one is still in flight, and nothing was
 * asked.
 */
let corridorRound: Promise<void> | null = null;
function pollCorridors(base: string, actor: number | null): boolean {
    if (corridorRound) return false;
    corridorRound = corridorsRound(base, actor).finally(() => {
        corridorRound = null;
    });
    return true;
}

async function corridorsRound(base: string, actor: number | null): Promise<void> {
    let list: api.CorridorView[];
    try {
        list = await api.corridors(base);
        if (!Array.isArray(list)) list = [];
    } catch (e) {
        // A 404 is a node with no such view: none. Anything else keeps the last.
        if (String(e).includes(': 404')) corridorsList.set([]);
        return;
    }
    corridorsList.set(list);
    if (actor === null || list.length === 0) {
        mySends.set([]);
        return;
    }
    try {
        const all = await Promise.all(
            list.map(async (c) =>
                (await api.corridorSends(base, c.partner, actor)).map((s) => ({
                    ...s,
                    // A row with no route is a payment to the partner's own member.
                    route: Array.isArray(s.route) ? s.route : [],
                    forwarded_from: s.forwarded_from ?? null,
                    partner: c.partner,
                })),
            ),
        );
        mySends.set(sendsNewestFirst(all.flat()));
    } catch {
        // The last list stands.
    }
}

/**
 * **How this ledger reaches `to`**, asked of the member's own node once, when
 * a pay code from that chain is scanned (`corridor.ts::planRoute`): never
 * polled. `null` where the node does not answer one (a node that predates
 * routes, or none reachable), which the search reads as no partner forwarding
 * there.
 */
export async function routeTo(to: string): Promise<api.RouteView | null> {
    const base = get(activeBase);
    if (!base) return null;
    try {
        const view = await api.corridorRoute(base, to);
        return view && typeof view === 'object' && Array.isArray(view.via) ? view : null;
    } catch {
        return null;
    }
}

// ------------------------------------------------------------- the poll ----

/**
 * **A refresh reads only what can have changed.** A member's signed reads
 * spend one bucket of the node's (`serve/core.rs::READ_BUCKET_CAPACITY`, 120
 * tokens and 30 a second), whichever of the member's devices signs them, and a
 * page of `/members` or `/contracts` costs eight (`serve/http.rs::read_cost`).
 * A node commits an empty block every second, so `/network`'s height says
 * nothing about what a read serves; its `moved_at` does: the height of the
 * last block that wrote it. The ledger views are read where the active node,
 * the actor or that marker changed since their last answer, or while the last
 * `/members` left a capacity out (it fills in a few a read,
 * `serve/views/members.rs::members_rows`), and no oftener than their floor
 * (`READ_FLOOR_MS`); the member's queue is read every poll, since the pool is
 * not ledger state.
 */
type LedgerView = 'members' | 'contracts' | 'proposals' | 'params' | 'member';

/**
 * The least time between two reads of a ledger view while the ledger moves:
 * the two listings at most every five seconds and the governance views every
 * ten; the member's own detail at every move, since it is the figure the
 * member acts on. `refreshSoon`, a read the member is waiting on, passes them.
 */
export const READ_FLOOR_MS: Readonly<Record<LedgerView, number>> = {
    members: 5_000,
    contracts: 5_000,
    proposals: 10_000,
    params: 10_000,
    member: 0,
};
/**
 * The longest a ledger view goes unread, whatever the marker says: the marker
 * is the node's word, and a frozen one must not freeze the wallet.
 */
export const READ_CEILING_MS = 30_000;
/** The least time between two reads of the corridors and of the member's sends across them. */
export const CORRIDORS_FLOOR_MS = 10_000;

interface ViewRead {
    /** When the view was last asked for, answered or not: the floor counts from it. */
    asked: number;
    /** The marker its last answer was read at; null for a node that serves none. */
    marker: number | null;
    /** When the poll that read its last answer began: the ceiling counts from it. */
    readAt: number;
}

/** What the poll has read from the active node for the acting member; either changing reads everything again. */
let lastReads: { scope: string; views: Partial<Record<LedgerView, ViewRead>>; owed: boolean; corridorsAt: number | null } = {
    scope: '',
    views: {},
    owed: false,
    corridorsAt: null,
};

/**
 * Since when the two views a purchase moves reflect the ledger, given the
 * marker the node serves now (`readingStartedAt`): a view read at that
 * marker, since this poll began; one read at another, since the poll that
 * read it began; one never read, never.
 */
function reflectedSince(views: Partial<Record<LedgerView, ViewRead>>, marker: number | null, started: number): number {
    let since = started;
    for (const view of ['members', 'member'] as const) {
        const last = views[view];
        const at = !last || !Number.isFinite(last.readAt) ? 0 : marker !== null && last.marker === marker ? started : last.readAt;
        since = Math.min(since, at);
    }
    return since;
}

/**
 * One poll of `base`: `'read'` where it answered, `'unanswered'` where its
 * `/network` read did not (`vouch.ts::UnansweredRead`, a budget refusal
 * aside), and `'failed'` for any other failure. Only `'failed'` counts toward
 * offline here; an unanswered node is the caller's to judge, since another
 * declared node may answer (`refreshNow`).
 */
async function pollActive(base: string, force: boolean): Promise<'read' | 'unanswered' | 'failed'> {
    const actor = get(currentActorId);
    const started = Date.now();
    const scope = `${base}\n${actor ?? ''}`;
    if (lastReads.scope !== scope) lastReads = { scope, views: {}, owed: false, corridorsAt: null };
    const reads = lastReads;
    let answered = false;
    try {
        // `/network` is the answer the poll hangs on, read FIRST and alone, so
        // every view read after it is at least as new as the marker it
        // carries. Vouched, and the same answer stands for this node in the
        // peers' round (`pollPeers`) where it was checked against the chain
        // that round counts with: one read of it a poll.
        const chainAsked = get(viewerChain);
        const own = await budgeted(() => vouchedGet<api.NetworkView>(base, '/network', chainAsked));
        answered = true;
        const net = own.body;
        networkView.set(net);
        // Every signature this device makes binds to a chain id — the
        // DECLARED one, never the node's answer (`signingChainId` for a
        // transaction, `viewerChainFor` for a read credential). The node's
        // answer only decides whether this device authenticates to it at all.
        viewerChain.set(viewerChainFor(declaredChainId(get(networkId), get(customChainId)), net.chain_id));
        void pollPeers(get(viewerChain) === chainAsked ? { url: base, answer: own } : undefined);
        const marker = typeof net.moved_at === 'number' ? net.moved_at : null;
        const due = (view: LedgerView): boolean => {
            const last = reads.views[view];
            if (!last) return true;
            const stale =
                marker === null || last.marker !== marker || started - last.readAt >= READ_CEILING_MS || (view === 'members' && reads.owed);
            return stale && (force || started - last.asked >= READ_FLOOR_MS[view]);
        };
        // Each view is read on its own, so one that meets the node's read
        // budget leaves the others landing and keeps its own last answer
        // (`lib/budget.ts`); what is not due keeps its last answer too.
        const read = <T>(view: LedgerView, ask: () => Promise<T>, answered: (v: T) => boolean = () => true): Promise<T | undefined> => {
            if (!due(view)) return Promise.resolve(undefined);
            const prior = reads.views[view];
            reads.views[view] = { asked: started, marker: prior?.marker ?? null, readAt: prior?.readAt ?? -Infinity };
            return optional(ask).then((v) => {
                if (v !== undefined && answered(v)) reads.views[view] = { asked: started, marker, readAt: started };
                return v;
            });
        };
        const [mems, ctrs, props, prm] = await Promise.all([
            read('members', () => api.members(base)),
            read('contracts', () => api.contracts(base)),
            read('proposals', () => api.proposals(base)),
            read('params', () => api.params(base)),
        ]);
        if (mems !== undefined) {
            membersList.set(mems);
            // A row read with the member's credential carries its keys, and
            // its capacity once a read paid for its cut: one without is owed.
            reads.owed = actor !== null && mems.some((m) => Array.isArray(m.keys) && m.capacity === undefined);
        }
        if (ctrs !== undefined) contractsList.set(ctrs);
        listTruncation.set({
            '/members': api.lastTruncation('/members'),
            '/contracts': api.lastTruncation('/contracts'),
        });
        if (props !== undefined) proposalsView.set(props);
        if (prm !== undefined) paramsView.set(prm);
        if (actor !== null) {
            // Only the ledger's own word about the member is an answer: an
            // error body of another kind is asked again at the next poll.
            const ledgersWord = (me: api.MemberDetail) => {
                const err = (me as { error?: unknown }).error;
                return err === undefined || /unknown member/i.test(String(err));
            };
            const [me, pend] = await Promise.all([
                read('member', () => api.memberDetail(base, actor), ledgersWord),
                optional(() => pendingEverywhere(base, actor)),
            ]);
            // Only the ledger's own word removes the member: an error body of
            // another kind (a credential this node did not take, a view it
            // refused) or no answer at all keeps the last reading, as a read
            // that failed is not a member that is gone.
            if (me !== undefined) {
                const err = (me as { error?: unknown }).error;
                if (err === undefined) {
                    myMember.set(me);
                    memberMissing.set(false);
                } else if (/unknown member/i.test(String(err))) {
                    myMember.set(null);
                    memberMissing.set(true);
                }
            }
            readingStartedAt.set(reflectedSince(reads.views, marker, started));
            // A node error is a 200 body of shape `{error}` — never a view. Storing
            // one would put a shape with no `awaiting_me` into `pendingView`, and a
            // consumer that reads `.awaiting_me.length` throws inside a store
            // subscriber, which wedges Svelte's notification queue and freezes the
            // whole UI until a reload. Keep the last good view instead.
            if (pend !== undefined && !(pend as any)?.error && Array.isArray((pend as any)?.awaiting_me)) pendingView.set(pend);
        } else {
            myMember.set(null);
            memberMissing.set(false);
            readingStartedAt.set(started);
            pendingView.set(await pollKeyed(base));
        }
        if (force || reads.corridorsAt === null || started - reads.corridorsAt >= CORRIDORS_FLOOR_MS) {
            if (pollCorridors(base, actor)) reads.corridorsAt = started;
        }
        failStreak = 0;
        nodeUp.set(true);
        firstLoadDone.set(true);
        return 'read';
    } catch (e) {
        // Said, because "Cannot reach the node" is what the member sees, and a
        // failure after the node answered is not that.
        console.warn('[poll] failed', e);
        if (!answered && isUnanswered(e)) return 'unanswered';
        pollFailed();
        return 'failed';
    }
}

/** A read the node did not answer, a budget refusal aside: that is an answer. */
function isUnanswered(e: unknown): boolean {
    return e instanceof UnansweredRead && !isBudgetRefusal(e);
}

/**
 * **Which of `urls` answer `/network` now**, asked all at once and each
 * bounded by the read's time, so a network of many nodes waits no longer than
 * one: those that did not answer fall silent, those that did are cleared of
 * it at once. An answer that will not open is judged where answers are
 * (`answerFault`) and answers nothing here. Returns the ones that answered.
 */
async function answering(urls: string[]): Promise<string[]> {
    const chain = get(viewerChain);
    const heardFrom = await Promise.all(
        urls.map((url) =>
            vouchedGet<api.NetworkView>(url, '/network', chain).then(
                () => true,
                (e: unknown) => {
                    if (isUnanswered(e)) fallSilent(url);
                    return false;
                },
            ),
        ),
    );
    const now = Date.now();
    const answered = urls.filter((_, i) => heardFrom[i]);
    for (const url of answered) heard(url, now, true);
    return answered;
}

/**
 * The poll for a key that has no account yet.
 *
 * Two questions, in this order. Has the ledger seated this key meanwhile? The
 * first trade lands from the OTHER party's device — the seller completing the
 * code the newcomer showed them, or a member recording a purchase from them —
 * so it is asked on every tick from here, wherever the app happens to be
 * open, and the identity is adopted the moment it answers. Until it does, the
 * pending queue is read BY KEY, since a trade a member opened naming this key
 * is the one thing the pool can hold for it.
 */
async function pollKeyed(base: string): Promise<api.PendingView | null> {
    const secret = get(pendingIdentity);
    if (!secret) return null;
    const key = derivePublicKey(secret);
    const keyHex = bytesToHex(Uint8Array.from(key));
    // Soft on failure: the public reads above already answered this tick, so
    // a refused keyed read is not "the node is down" and must not count
    // toward `nodeUp`; the next tick asks again.
    try {
        // No confirmed chain, no proof (`viewer.ts::keyProof`): this node is
        // not one this device authenticates to, so it is not asked.
        const whoProof = keyProof(key, secret, 'GET', `/whois/${keyHex}`, undefined, base);
        if (!whoProof) return null;
        const who = await api.whois(base, keyHex, whoProof);
        if (who.member !== null && who.member !== undefined) {
            // **Adopted only on what the validators signed** (`seatOf`): on
            // the reading node's word alone, a forged `{member: 999}` files
            // this key's secret under an id the ledger refuses, and the next
            // boot asks for a new key. Until it is confirmed, the queue is
            // still read by key below.
            const seated = await seatOf(key, secret, who.member);
            if (seated !== null) {
                adoptPendingSecret(seated);
                chooseActor(seated);
                return null;
            }
        }
        const queueProof = keyProof(key, secret, 'GET', `/pending/key/${keyHex}`, undefined, base);
        if (!queueProof) return null;
        return await api.pendingListByKey(base, keyHex, queueProof);
    } catch {
        return null;
    }
}

/**
 * **Which member holds `key`, as the validators signed it**: `/whois` asked of
 * every declared node with a fresh proof over this key each, believed where
 * validators holding more than a third of the known set's power vouched for
 * the same answer (`vouch.ts::confirmedRead`). `{ member: null }` is a
 * confirmed "nobody yet"; `undefined` is "nothing confirmed", which decides
 * nothing.
 */
export async function confirmedWhois(key: number[], secret: Uint8Array): Promise<{ member: number | null } | undefined> {
    const chain = get(viewerChain);
    if (!chain) return undefined;
    const path = `/whois/${bytesToHex(Uint8Array.from(key))}`;
    const value = await confirmedRead<{ member: number | null }>(
        get(networkNodes),
        path,
        chain,
        (body) => (body && body.error === undefined ? { member: typeof body.member === 'number' ? body.member : null } : null),
        (a, b) => a.member === b.member,
        (url) => {
            const proof = keyProof(key, secret, 'GET', path, undefined, url);
            return proof ? api.proofCredential(proof) : undefined;
        },
        (why) => console.info(`[whois] not confirmed: ${why}`),
    );
    return value ?? undefined;
}

/**
 * **Who a `/whois` needle names, as the validators signed it**: an address or
 * a key, asked of every declared node with a fresh proof of the ASKING
 * member's own key, believed only where validators holding more than a third
 * of the known set's power vouched for the same answer, member AND address
 * (`vouch.ts::confirmedRead`). `{ member: null }` is a confirmed "nobody";
 * `'unconfirmed'` is "nothing confirmed", which names nobody: a scanned pay
 * code's payee is a figure a hostile node must not be able to choose.
 */
export async function confirmedWhoisAddress(
    needle: string,
    secret: Uint8Array,
): Promise<{ member: number | null; address: string | null } | 'unconfirmed' | 'unanswered'> {
    const chain = get(viewerChain);
    if (!chain) return 'unconfirmed';
    const path = `/whois/${needle}`;
    let answered = null as number | null;
    const own = derivePublicKey(secret);
    const value = await confirmedRead<{ member: number | null; address: string | null }>(
        get(networkNodes),
        path,
        chain,
        (body) =>
            body && body.error === undefined && (body.member === null || typeof body.member === 'number')
                ? { member: body.member, address: typeof body.address === 'string' ? body.address.toLowerCase() : null }
                : null,
        (a, b) => a.member === b.member && a.address === b.address,
        (url) => {
            const proof = keyProof(own, secret, 'GET', path, undefined, url);
            return proof ? api.proofCredential(proof) : undefined;
        },
        (why, n) => {
            answered = n;
            console.info(`[whois] ${needle.slice(0, 8)}… not confirmed: ${why}`);
        },
    );
    // No node answered at all: there was nothing for the validators to vouch
    // for, and saying they withheld it would blame them for a network that is
    // down (`unanswered`).
    if (value === null && answered === 0) return 'unanswered';
    return value ?? 'unconfirmed';
}

/**
 * Can anything on this network ever confirm a figure? Only where a validator
 * set is expected for it (`setExpected`), read off the DECLARATION alone:
 * the share of the power the declared nodes answer for is measured from
 * attestations, which anybody on the path can strip, so it cannot be what
 * turns confirmation off. Where nothing ever can, every figure on screen is
 * the reading node's word, and a key's seat is read the same way rather than
 * never.
 */
export function confirmable(): boolean {
    return setExpected();
}

/** How often a key's seat is asked of every node while it is not confirmed. */
export const WHOIS_CONFIRM_MS = 10_000;
let lastSeatAsk = 0;

/**
 * **The member a key's seat is adopted as**, given what the reading node
 * `claimed`: the confirmed member, or null while nothing confirms it (asked
 * of every declared node at most every `WHOIS_CONFIRM_MS`). On a network
 * where nothing can ever confirm (`confirmable`), the claim, as every figure
 * there is.
 */
export async function seatOf(key: number[], secret: Uint8Array, claimed: number, now = Date.now()): Promise<number | null> {
    if (!confirmable()) return claimed;
    if (now - lastSeatAsk < WHOIS_CONFIRM_MS) return null;
    lastSeatAsk = now;
    return confirmedSeat(key, secret, claimed);
}

/** `seatOf` asked at once, for an act the member is waiting on (a phrase
 *  restored by hand, `ActorChoiceStep`). */
export async function confirmedSeat(key: number[], secret: Uint8Array, claimed: number): Promise<number | null> {
    if (!confirmable()) return claimed;
    const confirmed = await confirmedWhois(key, secret);
    return confirmed && confirmed.member !== null ? confirmed.member : null;
}

/**
 * **Whether the key held for member `id` still holds it**, for the boot-time
 * check that drops a stale actor (`App.svelte::validateActor`): `'not'` only
 * where the validators signed another answer for this key, `'unknown'` where
 * nothing confirmed one, which keeps the identity as an unreachable node
 * does. On a network where nothing can ever confirm, the reading node's word
 * (`claimed`), as every figure there is.
 */
export async function actorHolds(key: number[], secret: Uint8Array, id: number, claimed: number | null): Promise<'holds' | 'not' | 'unknown'> {
    if (!confirmable()) return claimed === id ? 'holds' : 'not';
    const confirmed = await confirmedWhois(key, secret);
    if (!confirmed) return 'unknown';
    return confirmed.member === id ? 'holds' : 'not';
}

/** Test hook: ask the seat again at once. */
export function resetSeatAskForTests(): void {
    lastSeatAsk = 0;
}

/**
 * **Re-check the validators this device declares** (Settings): ask every
 * declared node for its validator set, and replace the set held only if one of
 * them serves the declared fingerprint (`vouch.ts::recheckValidators`).
 * `false` where nothing was changed: no declaration, no node that answered, or
 * none serving the fingerprint.
 */
export async function recheckValidatorSet(chain: string): Promise<boolean> {
    const anchor = declaredSetAnchor(get(networkId), get(customValidatorSet));
    const urls = get(networkNodes);
    if (!chain || !anchor || urls.length === 0) return false;
    const answers = await Promise.all(
        urls.map(async (url): Promise<VouchedAnswer | null> => {
            try {
                return await vouchedGet(url, '/network', chain);
            } catch {
                return null;
            }
        }),
    );
    return recheckValidators(chain, anchor, answers.filter((a): a is VouchedAnswer => a !== null));
}

/**
 * Ask the active node which chain it serves and set `viewerChain` from it,
 * outside the poll — for a caller that must authenticate before the first
 * poll has run (the boot-time check that the held key is still this member's).
 * Returns the chain credentials may now be signed for, `''` for none.
 * Bounded like the poll's own read of it (`READ_TIMEOUT_MS`): a node that
 * takes the connection and never answers held this check, and the first
 * screen with it, for as long as the node was silent.
 */
export async function primeViewerChain(): Promise<string> {
    const base = get(activeBase);
    if (!base) return '';
    try {
        const net = await api.network(base, READ_TIMEOUT_MS);
        const chain = viewerChainFor(declaredChainId(get(networkId), get(customChainId)), net.chain_id);
        viewerChain.set(chain);
        return chain;
    } catch {
        return get(viewerChain);
    }
}

/** The refresh in flight, and the one asked for while it ran. */
let running: Promise<void> | null = null;
let queued: Promise<void> | null = null;
let queuedForce = false;

/**
 * **Read the node now**, as the floors allow (`READ_FLOOR_MS`), or past them
 * with `force` (`refreshSoon`). Refreshes never overlap: one asked for while
 * another runs is run once after it, whoever asked, and its promise is that
 * one's, so a caller that awaits it reads what was asked after it called.
 */
export function refresh(opts: { force?: boolean } = {}): Promise<void> {
    if (running) {
        queuedForce ||= !!opts.force;
        const next = () => {
            const force = queuedForce;
            queued = null;
            queuedForce = false;
            return refresh({ force });
        };
        queued ??= running.then(next, next);
        return queued;
    }
    running = refreshNow(!!opts.force).finally(() => {
        running = null;
    });
    return running;
}

async function refreshNow(force: boolean): Promise<void> {
    // A sidelining whose timer slept with the page has run out all the same.
    pruneSidelined();
    const base = get(activeBase);
    // No node selected — `custom` with the URL cleared. Reported as
    // unreachable rather than fetched: an empty base makes every read a
    // RELATIVE URL, which in the app resolves against its own asset origin
    // and fails as a 404 that reads like a broken node instead of an
    // unconfigured one.
    if (!base) {
        nodeUp.set(false);
        firstLoadDone.set(true);
        return;
    }
    // **Another declared node when this one does not answer.** Only the
    // network's declared nodes, never one a node named; one this device
    // stopped reading from is not asked. A network of one node polls it as
    // it always has, and is offline after two polls it does not answer.
    const others = readableNodes().filter((u) => u !== base);
    if (others.length === 0) {
        if ((await pollActive(base, force)) === 'unanswered') pollFailed();
        return;
    }
    // Every node it reads from fell silent at the last poll: all are asked
    // at once, and the first in declared order that answers is read from.
    if (get(silentNodes).includes(base)) {
        if ((await answering([base, ...others])).length === 0) return pollFailed();
        if ((await pollActive(get(activeBase), force)) === 'unanswered') pollFailed();
        return;
    }
    if ((await pollActive(base, force)) !== 'unanswered') return;
    // The node read from did not answer: the others are asked at once, and
    // reads move to the first in declared order that answers, in this same
    // poll, so the member never reads as offline while one does.
    fallSilent(base);
    if ((await answering(others)).length === 0) return pollFailed();
    if ((await pollActive(get(activeBase), force)) === 'unanswered') pollFailed();
}

/** The poll's own tick: skipped while a refresh is in flight, never queued behind it. */
function tick(): void {
    if (running === null) void refresh();
}

/**
 * The device's own comment on its binding, kept honest.
 *
 * This instance is bound to ONE community — embedded in Tauri, a fixed URL in
 * the browser — and that is the community it acts in. What it is not bound to
 * is the set of communities it can WATCH: a member of two is exactly what a
 * correspondent is (§Model), and the secret that completes a leg here is published
 * over there. `lib/communities.ts` holds the ones this device watches, and
 * `lib/legwatch.ts` is what does the watching.
 */

let timer: ReturnType<typeof setInterval> | null = null;

/**
 * The foreground poll's pace, in milliseconds (background mode's is
 * `background.ts::BACKGROUND_INTERVAL_MS`, under the same rules). Each tick
 * reads `/network` once and the member's queue, and the ledger views only
 * where they can have changed (`pollActive`): a member whose ledger moves at
 * every poll spends about 4.2 tokens a second of its read budget, 20 at a
 * poll that reads a page of everything, and one at a poll whose marker stood
 * still (`__tests__/poll-cost.test.ts`).
 */
export const POLL_MS = 1500;

export function startPolling(intervalMs = POLL_MS): void {
    stopPolling();
    void refresh();
    timer = setInterval(tick, intervalMs);
}

/**
 * Re-pace a poll that is already running, and do nothing otherwise.
 *
 * The cadence is a function of whether anybody is watching the screen
 * (`lib/background.ts`), and that question is asked from a `visibilitychange`
 * handler that can fire before the vault has opened. Starting a poll from
 * there would read the pool with no identity resolved, so this only ever
 * changes the rate of a poll `App.svelte` has already started.
 */
export function setPollInterval(intervalMs: number): void {
    if (timer === null) return;
    startPolling(intervalMs);
}

export function stopPolling(): void {
    if (timer !== null) {
        clearInterval(timer);
        timer = null;
    }
}

// Re-poll immediately when the acting identity or the selected network
// changes. `activeBase` covers both network entries and a custom URL edit.
currentActorId.subscribe(() => {
    if (timer !== null) void refresh();
});
activeBase.subscribe(() => {
    if (timer !== null) void refresh();
});

/**
 * After a submit: polls a few times in quick succession so the committed
 * result shows up as soon as the (150 ms tick) consensus lands it, past the
 * floors (`READ_FLOOR_MS`): what is read is still only what the marker says
 * moved.
 */
export function refreshSoon(): void {
    setTimeout(() => void refresh({ force: true }), 400);
    setTimeout(() => void refresh({ force: true }), 1200);
}

// ------------------------------------------------------------- derived -----

/** The current actor's row in the members list (cheap summary). */
export const mySummary = derived(
    [membersList, currentActorId],
    ([$members, $id]) => $members.find((m) => m.id === $id) ?? null,
);
