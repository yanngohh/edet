/**
 * "Somebody is waiting on you" — the other half of what background mode is
 * for.
 *
 * The acceptance rule notifies what it SIGNED (`lib/background.ts`). That
 * covers the requests it was allowed to decide; everything else is precisely
 * what it was not, and those are the ones that need a person. A wallet left
 * running on a till so it can answer while nobody is looking, which then says
 * nothing when it cannot answer, has kept the easy half of the promise.
 *
 * What can be waiting is **a signature request** the rule left in the hold
 * band, or one out of its lane entirely (a key rotation, a governance vote, a
 * purchase carrying an arbitration panel). It is in the pending pool under
 * Requests. The date a member must not miss — a debt falling due — is
 * announced by its own module (`lib/due.ts`) through the same rule.
 *
 * **Announced once, and only after the rule has had its pass.** An entry is
 * notified when it is still awaiting on a SECOND consecutive poll and the
 * rule did not take it (`autosign.ts::ruleTook`), so a member is not told a
 * purchase needs them and then told it was signed for them a moment later.
 * The pool is no witness to what the rule took: the poll a signature asks
 * for reads the other nodes' copies from before it (`node.ts::
 * pendingEverywhere`), and a slow dry run spans a poll. The cost is one poll
 * of delay on a message that is not urgent by construction — it is waiting
 * for a human.
 */

import { get } from 'svelte/store';
import { _ as _t } from 'svelte-i18n';

import { formatNumber } from '../common/functions';
import { currentActorId, pendingIdentity } from './actors';
import { ruleTook } from './autosign';
import { derivePublicKey } from './crypto';
import { memberName } from './display';
import { epochDate } from './epoch';
import { CHANNEL_NEWCOMERS, CHANNEL_WAITING, notifyIfAway } from './background';
import { contractsList, membersList, networkView, pendingView } from './node';
import { netsEntirely, owedTo, toMinor } from './repay';
import type { ContractView } from './api';
import { txSummary } from './txSummary';
import { lsGet, lsSet } from '../common/safeStorage';

/**
 * Digests already announced, so a request waiting for a week is one
 * notification and not one per poll.
 *
 * Persisted, and bounded: a restart must not re-announce a week's worth of
 * requests at once, which is the shape this failure would take on a device
 * that is restarted often. Keyed by actor: another identity's inbox is not
 * this one's.
 */
const KEY = 'edet-announced';
const MAX_ANNOUNCED = 200;

function load(actor: number | null): Set<string> {
    if (actor === null) return new Set();
    try {
        const raw = lsGet(KEY);
        if (!raw) return new Set();
        const parsed = JSON.parse(raw);
        if (!parsed || parsed.actor !== actor || !Array.isArray(parsed.ids)) return new Set();
        return new Set(parsed.ids.slice(0, MAX_ANNOUNCED));
    } catch {
        return new Set();
    }
}

function save(actor: number | null, ids: Set<string>): void {
    if (actor === null) return;
    lsSet(KEY, JSON.stringify({ actor, ids: [...ids].slice(-MAX_ANNOUNCED) }));
}

let announced = new Set<string>();
/** Digests seen on the previous poll, which is what "the rule left it" means. */
let seenLastPoll = new Set<string>();

/** The key this device holds with no account yet, read only where no member
 *  is acting: a request naming it is said to it as "you", as on Requests. */
function ownKeyWithoutAccount(): number[] | null {
    if (get(currentActorId) !== null) return null;
    const secret = get(pendingIdentity);
    return secret ? derivePublicKey(secret) : null;
}

/**
 * One line for a waiting request: the same summary the Requests page shows.
 * Never throws — it is called from a store subscription.
 */
function describe(tx: Record<string, any>): string {
    try {
        const dust = get(networkView)?.dust ?? 0;
        // **Said to this member where they are a party**, as the Requests
        // card says it: a notice about their own sale would otherwise name
        // them by an address they do not read as their own.
        return txSummary(tx, {
            t: get(_t),
            nameOf: get(memberName),
            fmt: (n, d) => formatNumber(n, d ?? 2),
            dateOf: get(epochDate),
            epoch: get(networkView)?.epoch,
            coverHorizon: get(networkView)?.cover_horizon_epochs,
            netsEntirely: (x) => netsEntirely(x, get(contractsList), dust),
            me: get(currentActorId),
            myKey: ownKeyWithoutAccount(),
        });
    } catch {
        return '';
    }
}

/**
 * **A repayment waiting on me that must be signed before the day closes.**
 *
 * A repayment in kind is the creditor buying, and it counts only once the
 * creditor signs; the sweep at the boundary marks an IOU still unpaid past its
 * date a default. So a repayment of an IOU due today or tomorrow is not
 * "waiting for you" like any request: it has a deadline, and it is the
 * creditor's signature that meets it. Read off the rows it nets, earliest due
 * first, the way the ledger nets them (`lib/repay.ts`): the first live row it
 * reaches is the one whose date binds — a defaulted row before it is marked
 * already, and every row after it falls due later. `null` for anything else —
 * a purchase that pays, a debt already marked, a date further out.
 */
export function repaymentDue(
    tx: Record<string, any>,
    contracts: ContractView[],
    me: number | null,
    epoch: number | undefined,
    dust = 0,
): 'today' | 'tomorrow' | null {
    const b = tx?.Sale;
    if (me === null || epoch === undefined || !b) return null;
    const seller = b.seller && typeof b.seller === 'object' && 'Member' in b.seller ? b.seller.Member : null;
    const buyer = b.buyer && typeof b.buyer === 'object' && 'Member' in b.buyer ? b.buyer.Member : null;
    if (buyer !== me || seller === null) return null;
    if (!netsEntirely(tx, contracts, dust)) return null;
    let unpaid = toMinor(b.amount);
    for (const c of owedTo(contracts, seller, me)) {
        if (unpaid <= 0) break;
        unpaid -= toMinor(c.creditor_part);
        if (c.status !== 'active') continue;
        const left = c.maturity_epoch - epoch;
        if (left <= 0) return 'today';
        if (left === 1) return 'tomorrow';
        return null;
    }
    return null;
}

/**
 * **A first purchase from a key with no account yet, naming this member as the
 * seller**: the request an invitation opens. It is not like the rest of what
 * waits: it seats a row on this member's standing, and whoever scanned the QR
 * is standing there to be answered, so it has its own channel — one a member
 * can keep loud while silencing the rest.
 */
export function newcomerPurchase(tx: Record<string, any>, me: number | null, knownKeys: Set<string>): boolean {
    const sale = tx?.Sale;
    if (me === null || !sale) return false;
    const seller = sale.seller && typeof sale.seller === 'object' && 'Member' in sale.seller ? sale.seller.Member : null;
    const buyer = sale.buyer && typeof sale.buyer === 'object' && 'Key' in sale.buyer ? (sale.buyer.Key as number[]) : null;
    if (seller !== me || buyer === null) return false;
    return !knownKeys.has(buyer.map((b) => b.toString(16).padStart(2, '0')).join(''));
}

/** The title a waiting request is announced under. */
function requestTitle(tx: Record<string, any>): string {
    const t = get(_t);
    const net = get(networkView);
    switch (repaymentDue(tx, get(contractsList), get(currentActorId), net?.epoch, net?.dust ?? 0)) {
        case 'today':
            return t('waiting.repayTodayTitle', { default: 'A sale paying down a debt due today needs your signature' });
        case 'tomorrow':
            return t('waiting.repayTomorrowTitle', { default: 'A sale paying down a debt due tomorrow needs your signature' });
        default:
            return t('waiting.requestTitle', { default: 'Waiting for you' });
    }
}

let unsubscribers: Array<() => void> = [];

/**
 * Start announcing what is waiting. Idempotent, and safe to call before the
 * first poll: nothing is announced until an entry has survived one.
 */
export function startWaitingNotices(): void {
    if (unsubscribers.length > 0) return;
    announced = load(get(currentActorId));

    const onActor = currentActorId.subscribe((id) => {
        announced = load(id);
        seenLastPoll = new Set();
    });

    const onPending = pendingView.subscribe((p) => {
        const entries = p?.awaiting_me ?? [];
        const now = new Set(entries.map((e) => e.digest));
        for (const entry of entries) {
            // Still here after a full poll, and not the rule's.
            if (!seenLastPoll.has(entry.digest)) continue;
            if (ruleTook(entry.digest)) continue;
            if (announced.has(entry.digest)) continue;
            announced.add(entry.digest);
            const t = get(_t);
            const newcomer = newcomerPurchase(entry.tx, get(currentActorId), new Set(get(membersList).flatMap((m) => m.keys ?? [])));
            void notifyIfAway(
                newcomer
                    ? t('waiting.newcomerTitle', { default: 'A new account wants to buy from you' })
                    : requestTitle(entry.tx),
                describe(entry.tx) ||
                    t('waiting.requestBody', { default: 'A request needs your signature. Open edet to decide it.' }),
                newcomer ? CHANNEL_NEWCOMERS : CHANNEL_WAITING,
            );
        }
        seenLastPoll = now;
        // Forget what has left the pool, or the set grows for the life of the
        // device; the bound above is a backstop, not the mechanism.
        announced = new Set([...announced].filter((d) => now.has(d)));
        save(get(currentActorId), announced);
    });

    unsubscribers = [onActor, onPending];
}

export function stopWaitingNotices(): void {
    for (const u of unsubscribers) u();
    unsubscribers = [];
    seenLastPoll = new Set();
}

/** Test-only: forget what has been announced and what was seen. */
export function resetWaitingForTests(): void {
    announced = new Set();
    seenLastPoll = new Set();
}
