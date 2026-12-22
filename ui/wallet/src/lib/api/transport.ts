/**
 * The wire to a node: the viewer's credential, the one place an answer is opened, the attestation
 * and clear-posting policy `node.ts` wires in, and the authenticated reads and sealed posts built
 * on them.
 */

import { ATTEST_HEADER } from "../attest";
import { bytesToHex, hexToBytes } from "../crypto";
import { SEALED_HEADER, SEALED_VERSION, SealedAnswerError, bodyIsSealed, openAnswer, padJson, seal, type Opener } from "../sealed";
// Type-only: erased at compile time, so this does not create a runtime
// import cycle with viewer.ts.
import type { KeyProof, SignedRead } from "../viewer";
import { nonceHeader } from "./party";

// ------------------------------------------------------------ transport ----

export function isTauri(): boolean {
    return typeof window !== "undefined" && !!((window as any).__TAURI_INTERNALS__ || (window as any).__TAURI__);
}

// ---------------------------------------------------- authenticated reads ----
// the paper's §Implementation.
//
// **Every read signs its own credential** (`lib/viewer.ts`): the acting
// member's id, a signature over the method, the path, the body as sent, a
// timestamp and a fresh nonce, spent by the node at its first presentation.
// There is no bearer token to mint, hold, expire or re-mint, and no 401 to
// retry on: a read whose credential is refused is a failed read.
//
// **And every signed read comes back SEALED to the key that signed it**
// (`lib/sealed.ts`), opened here and nowhere else (`answerBody`), before it is
// parsed. An anonymous read comes back in the clear.
//
// lib/api stays decoupled from lib/viewer.ts (which itself depends on
// lib/actors.ts) via setters `lib/node.ts` wires once at startup — this file
// has no import of the identity layer, so there is no cycle to reason about.

/** The credential that authenticates `method path` with `body` (the bytes as
 *  sent, none for a read) to the node at `base` as the acting member, or
 *  `undefined` before unlock (no secret yet), which reads as anonymous. */
type ViewerSigner = (method: string, path: string, body: Uint8Array | undefined, base: string) => SignedRead | undefined;

let signAs: ViewerSigner = () => undefined;

/** Wire the acting member's credential into every read. Call once. */
export function configureViewer(signer: ViewerSigner): void {
    signAs = signer;
}

/** The credential the acting member signs for `method path` with `body` to the node at `base`, or `undefined` before unlock. */
export function credentialFor(method: string, path: string, body: Uint8Array | undefined, base: string): SignedRead | undefined {
    return signAs(method, path, body, base);
}

/**
 * Told when an answer will not open: which node, which path, why, and whether
 * a key of the known set ATTESTED it (`answerBody`), which is what makes it
 * the node's own answer rather than anybody's on the path.
 */
let onFault: (base: string, path: string, fault: string, attested: boolean) => void = () => {};

/** Wire what happens to a node whose answer does not open (`node.ts::strike`,
 *  `node.ts::sideline`). */
export function onSealedFault(handler: (base: string, path: string, fault: string, attested: boolean) => void): void {
    onFault = handler;
}

/**
 * Whether a key this device counts attested an answer from `base`, over
 * `nonce` and the bytes that arrived: wired by `node.ts`
 * (`configureAttestation`), which holds the known set and the chain. Until it
 * is wired nothing is attested.
 */
type AttestationJudge = (base: string, path: string, nonce: Uint8Array, raw: Uint8Array, header: string | null) => boolean;
let judgeAttestation: AttestationJudge = () => false;

/** Wire the judge of a plain read's attestation. Call once. */
export function configureAttestation(judge: AttestationJudge): void {
    judgeAttestation = judge;
}

/**
 * **The one place an answer is opened.** A read this device signed must come
 * back sealed to the key that signed it, and one it did not sign must come
 * back in the clear (`sealed.ts::openAnswer`). Anything else throws, never
 * silently a null.
 *
 * **Who is to blame is what a key of the known set signed.** The attestation
 * signs the BODY as served and nothing else, and sealing is confidentiality,
 * never integrity: anybody on a plain-HTTP path can drop `x-edet-sealed`,
 * re-address an envelope or seal one of their own. So an answer that will not
 * open counts against its node (`attested` true, a strike) only where a key of
 * the known set attested it (`attested()`), and then it is judged by the body
 * alone: an envelope the header no longer announces opens as the node sealed
 * it. Anything else is a transport fault, which the node is not blamed for.
 *
 * `raw` is the bytes as they arrived, which is what a validator's attestation
 * signs (`vouch.ts::vouchedGet` checks it before calling this).
 */
export function answerBody(
    base: string,
    path: string,
    sealedHeader: string | null,
    raw: Uint8Array,
    opener?: Opener,
    attested: () => boolean = () => false,
): Uint8Array {
    try {
        return openAnswer(sealedHeader, raw, opener);
    } catch (e) {
        if (!(e instanceof SealedAnswerError)) throw e;
        if (attested()) {
            try {
                return openAnswer(bodyIsSealed(raw) ? SEALED_VERSION : null, raw, opener);
            } catch (signed) {
                if (signed instanceof SealedAnswerError) onFault(base, path, signed.fault, true);
                throw signed;
            }
        }
        onFault(base, path, e.fault, false);
        throw e;
    }
}

/**
 * **What a submission is sealed to, per node**: the consensus key that
 * attested this device's last attested read from that URL, when that key is
 * one of the validator set the wallet knows, with the chain it attested on
 * (`vouch.ts::vouchedGet` records it). A URL that never attested — a node with
 * no consensus power — has no entry and is posted to in the clear.
 *
 * **An unsigned answer moves nothing.** A key is replaced only by another key
 * of the set attesting from the same URL, never forgotten because an answer
 * came back unsigned: forgetting would let anybody on the path who strips the
 * attestation header turn every later submission back into the clear. What it
 * costs is a URL handed to a node holding no key, which refuses the sealed
 * body (400) until a key of the set attests there again — refused, never
 * read, and never silently sent in the clear.
 */
const sealTargets = new Map<string, { key: Uint8Array; chain: string }>();

/** Record what signed the last read from `base`: a key of the known set
 *  replaces the one held; `null` (unsigned, or signed by a key the wallet does
 *  not count) leaves it as it is. */
export function noteAttestation(base: string, keyHex: string | null, chain: string): void {
    if (keyHex === null || !chain) return;
    sealTargets.set(base, { key: hexToBytes(keyHex), chain });
}

/** The key (hex) a submission to `base` is sealed to, or null: the key an
 *  attested fault from that URL is held to (`node.ts`'s judge). */
export function sealTargetHex(base: string): string | null {
    const target = sealTargets.get(base);
    return target ? bytesToHex(target.key) : null;
}

/** The consensus key (hex) that attested this device's last attested read from
 *  `base` on `chain`, which a credential for that node is signed to
 *  (`viewer.ts::configureNodeKeys`); `null` where no key of the set has, or the
 *  key attested on another chain. */
export function attestedNodeKey(base: string, chain: string): string | null {
    const target = sealTargets.get(base);
    return target && target.chain === chain ? bytesToHex(target.key) : null;
}

/**
 * **A submission the wallet will not post in the clear**: the URL is one of the
 * network's declared nodes and this network has a validator set, yet no key
 * of it has attested from that URL, so there is nothing to seal to. Posting
 * it anyway would put the body — a purchase's amount — on the wire, and an
 * attacker who strips the attestation off a node's first reads would get
 * every submission of the session that way.
 */
export class NotAttestedError extends Error {
    constructor(public readonly base: string) {
        super(`not-attested: ${base}`);
        this.name = "NotAttestedError";
    }
}

/**
 * When a submission may not go in the clear (`refuses`), how to ask a node for
 * the attestation it lacks (`attest`, one vouched round), and which other
 * declared node a submission it still cannot seal may go to instead
 * (`fallback`): wired by `node.ts` (`configureClearPolicy`). Until it is wired
 * nothing is refused.
 */
export interface ClearPolicy {
    refuses: (base: string) => boolean;
    attest: (base: string) => Promise<void>;
    /** Another of the network's declared nodes a key of the set has attested
     *  from, or null: a follower that never attests is no validator's node,
     *  and refusing every submission while one is the reading node left its
     *  member nothing to submit through. */
    fallback?: (base: string) => string | null;
}
let clearPolicy: ClearPolicy = { refuses: () => false, attest: async () => {}, fallback: () => null };

/** Wire the clear-posting policy. Call once. */
export function configureClearPolicy(policy: ClearPolicy): void {
    clearPolicy = policy;
}

/** Told which node a submission went to when it was not the one asked
 *  (`ClearPolicy.fallback`), so the member is told too. */
let submittedElsewhere: (asked: string, used: string, path: string) => void = () => {};

/** Wire what the member is told when a submission goes to another node. */
export function onSubmittedElsewhere(handler: (asked: string, used: string, path: string) => void): void {
    submittedElsewhere = handler;
}

/**
 * **A submission's body, sealed to the validator whose node it is posted to**
 * (`lib/sealed.ts`, opened by `crates/node/src/serve/http.rs::SealedJson`),
 * or in the clear to a node that never attested — unless this network has a
 * validator set and the URL is one of its declared nodes, where it throws
 * `NotAttestedError` instead (`ClearPolicy`). A purchase carries its amount,
 * and this is what keeps it off the wire; sealing holds against validators'
 * nodes, and the node takes either.
 */
export function sealedBody(base: string, body: unknown): { body: string | Uint8Array; headers: Record<string, string> } {
    const json = JSON.stringify(body);
    const target = sealTargets.get(base);
    if (!target) {
        if (clearPolicy.refuses(base)) throw new NotAttestedError(base);
        return { body: json, headers: { "content-type": "application/json" } };
    }
    return {
        body: seal(target.chain, target.key, padJson(new TextEncoder().encode(json))),
        headers: { "content-type": "application/json", [SEALED_HEADER]: SEALED_VERSION },
    };
}

/**
 * POST `body` to `path`, sealed where `sealedBody` says, and signed by `sign`
 * where the caller authenticates the request.
 *
 * **The credential is signed over the bytes that go on the wire**, once the
 * node and the sealing are decided: the envelope where the body is sealed, the
 * JSON where it is not. The node digests what arrives before it opens
 * anything (`crates/node/src/serve/http.rs::bind_body`), so a credential signed
 * over anything else is refused, and one signed over these cannot be moved
 * onto another body by whoever is on the path.
 *
 * A URL with nothing to seal to is asked for an attestation ONCE (a vouched
 * round, `ClearPolicy.attest`): a fresh wallet's first seconds, before the
 * round that adopts the set has seeded the targets, are a wait, not a
 * submission in the clear. **Still nothing to seal to, it goes sealed to
 * another declared node a key of the set has attested from**
 * (`ClearPolicy.fallback`), and the member is told which
 * (`onSubmittedElsewhere`); it is refused only when no declared node has
 * attested. Answers the response, the node that gave it and the credential it
 * carried.
 */
export async function postSealed(
    base: string,
    path: string,
    body: unknown,
    sign?: (wire: Uint8Array, to: string) => SignedRead | undefined,
    timeoutMs?: number,
): Promise<{ res: Response; to: string; viewer?: SignedRead }> {
    let to = base;
    let sealed: { body: string | Uint8Array; headers: Record<string, string> };
    try {
        sealed = sealedBody(base, body);
    } catch (e) {
        if (!(e instanceof NotAttestedError)) throw e;
        await clearPolicy.attest(base);
        try {
            sealed = sealedBody(base, body);
        } catch (again) {
            if (!(again instanceof NotAttestedError)) throw again;
            const other = clearPolicy.fallback?.(base) ?? null;
            if (other === null || other === base || !sealTargets.has(other)) throw again;
            sealed = sealedBody(other, body);
            to = other;
            submittedElsewhere(base, other, path);
        }
    }
    // A string goes out as its UTF-8 bytes, which is what is signed.
    const wire = typeof sealed.body === "string" ? new TextEncoder().encode(sealed.body) : sealed.body;
    const viewer = sign?.(wire, to);
    const ask = (signal?: AbortSignal) =>
        fetch(`${to}${path}`, {
            method: "POST",
            headers: { ...sealed.headers, ...(viewer?.headers ?? {}) },
            body: sealed.body as BodyInit,
            signal,
        });
    if (timeoutMs === undefined) return { res: await ask(), to, viewer };
    // Bounded as `read` is: abandoned at the deadline even by a transport
    // that does not heed the abort.
    const ctl = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const deadline = new Promise<never>((_, reject) => {
        timer = setTimeout(() => {
            ctl.abort();
            poolDeadlines += 1;
            reject(new Error(`${path}: no answer in ${timeoutMs} ms`));
        }, timeoutMs);
    });
    try {
        return { res: await Promise.race([ask(ctl.signal), deadline]), to, viewer };
    } finally {
        clearTimeout(timer);
    }
}

/**
 * **How long a dry run, a signature or a decline on the pending pool is
 * waited for.** The acceptance rule awaits these inside its sweep, one
 * sweep at a time, so a node that takes the connection and never answers
 * held the rule for the life of the page: nothing after it was decided. A
 * dry run past it is asked again at the next poll; a signature or a decline
 * past it is not, and stays in the inbox for the member.
 */
export const POOL_POST_TIMEOUT_MS = 15_000;

let poolDeadlines = 0;
/**
 * **How many dry runs, signatures and declines have run out their deadline**
 * (`POOL_POST_TIMEOUT_MS`) since the page began. A call that fails says so as
 * an error or as `false`, and neither says that the node took the connection
 * and never answered: the acceptance rule reads this before and after each
 * request, so one silence costs a sweep one deadline and not one a request
 * (`autosign.ts::sweep`).
 */
export function poolDeadlinesMissed(): number {
    return poolDeadlines;
}

/** An answer as JSON, opened first: the clear answer to an anonymous read
 *  is read as it is, anything else through `answerBody`, where a fault is
 *  judged by whether a validator signed it (`nonce` is what the read asked
 *  with). */
export async function answerJson<T>(base: string, path: string, res: Response, opener?: Opener, nonce?: Uint8Array): Promise<T> {
    const sealedHeader = res.headers?.get(SEALED_HEADER) ?? null;
    if (opener === undefined && sealedHeader === null) return res.json();
    const raw = new Uint8Array(await res.arrayBuffer());
    // A POST asks with no nonce, so nothing attests its answer.
    const attested = () =>
        nonce !== undefined && judgeAttestation(base, path, nonce, raw, res.headers?.get(ATTEST_HEADER) ?? null);
    return JSON.parse(new TextDecoder().decode(answerBody(base, path, sealedHeader, raw, opener, attested))) as T;
}

/**
 * A read of a PUBLIC endpoint, sent with no credential.
 *
 * `/network` is the same for every caller and gated by nothing, and it is the
 * one read this client makes of every declared node on every poll: a
 * signature there would spend a credential to learn nothing a stranger is not
 * told. Bounded by `timeoutMs` where one is given, as `read` is.
 */
export async function readPublic<T>(base: string, path: string, timeoutMs?: number): Promise<T> {
    const asked = nonceHeader();
    return bounded(path, timeoutMs, async (signal) => {
        const res = await fetch(`${base}${path}`, { headers: asked.headers, signal });
        if (!res.ok) throw new Error(`${path}: ${res.status}`);
        return answerJson<T>(base, path, res, undefined, asked.nonce);
    });
}

/**
 * `ask`, abandoned at `timeoutMs` where one is given: the call rejects at the
 * deadline even by a transport that does not heed the abort, so its caller is
 * never held by a node that takes the connection and says nothing. With no
 * deadline it is `ask` as it is.
 */
async function bounded<T>(path: string, timeoutMs: number | undefined, ask: (signal?: AbortSignal) => Promise<T>): Promise<T> {
    if (timeoutMs === undefined) return ask();
    const ctl = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const deadline = new Promise<never>((_, reject) => {
        timer = setTimeout(() => {
            ctl.abort();
            reject(new Error(`${path}: no answer in ${timeoutMs} ms`));
        }, timeoutMs);
    });
    try {
        return await Promise.race([ask(ctl.signal), deadline]);
    } finally {
        clearTimeout(timer);
    }
}

/**
 * One read of a node that is not `activeBase`, carrying `credential` — the
 * caller signs it for that node and that path — and BOUNDED: a node that
 * never answers rejects after `timeoutMs` rather than holding its caller for
 * ever. The acceptance rule awaits these inside its sweep, and a call that
 * never returns is not an error a `catch` can see.
 */
export async function readElsewhere<T>(
    base: string,
    path: string,
    credential?: SignedRead,
    timeoutMs = 5000,
): Promise<T> {
    const ctl = new AbortController();
    const timer = setTimeout(() => ctl.abort(), timeoutMs);
    try {
        const asked = nonceHeader();
        const res = await fetch(`${base}${path}`, {
            headers: { ...asked.headers, ...(credential?.headers ?? {}) },
            signal: ctl.signal,
        });
        if (!res.ok) throw new Error(`${path}: ${res.status}`);
        return await answerJson<T>(base, path, res, credential?.opener, asked.nonce);
    } finally {
        clearTimeout(timer);
    }
}

/**
 * One authenticated read: `credential` when the caller brings its own (a key
 * proof during onboarding), the acting member's otherwise, and none before
 * unlock.
 *
 * One transport. The app embeds no node — it is a client of whichever node
 * the member picked — so every read is this fetch, with the same credential
 * the browser sends.
 */
export async function read<T>(base: string, path: string, credential?: SignedRead, timeoutMs?: number): Promise<T> {
    const viewer = credential ?? signAs("GET", path, undefined, base);
    const asked = nonceHeader();
    // Bounded where a deadline is given (`bounded`).
    return bounded(path, timeoutMs, async (signal) => {
        const res = await fetch(`${base}${path}`, { headers: { ...asked.headers, ...(viewer?.headers ?? {}) }, signal });
        if (!res.ok) throw new Error(`${path}: ${res.status}`);
        return answerJson<T>(base, path, res, viewer?.opener, asked.nonce);
    });
}

/** A key proof as the credential a read carries. */
export function proofCredential(proof: KeyProof): SignedRead {
    return {
        // Mirrors the constants in `crates/node/src/serve/auth.rs`. A
        // mismatch fails closed — the node reads no credential and answers
        // `forbidden` — never open.
        headers: {
            "x-edet-viewer-key": proof.key,
            "x-edet-viewer-sig": proof.sig,
            "x-edet-viewer-ts": String(proof.ts),
            "x-edet-viewer-nonce": proof.nonce,
            ...(proof.node ? { "x-edet-viewer-node": proof.node } : {}),
        },
        opener: proof.opener,
    };
}
