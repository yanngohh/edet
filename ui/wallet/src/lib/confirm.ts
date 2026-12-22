/**
 * **Is what the screen shows what the validators signed?** A figure on screen
 * is what the reading node answered; this asks every declared node the same
 * question (`vouch.ts::confirmedRead`) and compares the value validators
 * holding more than a third of the voting power vouched for with the one shown.
 *
 * Three answers, and the third is the one that matters: `confirmed` (the same
 * figures), `unconfirmed` (too few signatures — a silent network, no validator
 * set, honest nodes a few blocks apart, or a figure the screen does not have
 * yet), and `contradicted` (the validators signed something else: the reading
 * node is misreporting, and the member should not act on what it shows).
 *
 * Each question is a path and the figures compared on it, the same function
 * applied to what is shown and to each signed answer. The figures are the
 * ones a screen displays AND every honest node serves identically: a list row
 * the node could not afford to compute a capacity for has none, so it reads
 * unconfirmed rather than contradicted.
 */
import { get } from 'svelte/store';

import type { ContractView } from './api';
import { currentActorId } from './actors';
import { HEIGHT_WINDOW } from './attest';
import { activeBase, confirmable, networkNodes, networkView, refresh, STRIKES, STRIKE_GAP_MS } from './node';
import { recordNamed } from './named';
import { memberCredential, viewerChain } from './viewer';
import { confirmedRead } from './vouch';

export type Confirmation = 'confirmed' | 'unconfirmed' | 'contradicted';

/** Re-asked at most this often per question: a screen re-renders every poll. */
export const CONFIRM_TTL_MS = 30_000;
const cache = new Map<string, { at: number; shown: string; result: Promise<Confirmation> }>();

type Figures = (body: any) => string | null;

/** `names` of `body` as a comparable string, or null when any is absent or
 *  the body is an error. */
function fields(names: string[]): Figures {
    return (body) => {
        if (!body || typeof body !== 'object' || body.error !== undefined) return null;
        const v = names.map((f) => body[f]);
        return v.some((x) => x === undefined) ? null : JSON.stringify(v);
    };
}

function contractFigures(c: ContractView): unknown[] {
    return [
        c.id,
        c.debtor,
        c.creditor,
        c.outstanding,
        c.original,
        c.status,
        c.maturity_epoch,
        c.covered,
        c.uncovered,
        c.owed,
        c.community_part,
        c.creditor_part,
        c.in_kind,
    ];
}

/**
 * Who an account is: its id and the address it was seated with. The same for
 * every reader, so it is asked of the validators with or without a credential
 * (`confirmIdentity`).
 */
export const identityFigures = fields(['id', 'address']);
/** The inputs of the advisory score. */
export const riskFigures = fields(['backing', 'debt', 'open_default', 'd_in', 'd_out']);
/** What a community row shows another member: the list's figures a member
 *  detail also serves, in the same form. The debt and the balance both, since
 *  the row shows the one signed figure made of them (`display.ts::debtFigure`). */
export const rowFigures = fields(['capacity', 'balance', 'debt', 'open_default']);
/** A member's own standing, as My wallet shows it: the balance and the epoch
 *  stamped on each part of it, beside what backs them and what they owe. */
export const standingFigures = fields([
    'balance',
    'balance_parts',
    'capacity',
    'backing',
    'conferrable',
    'debt',
    'operation_bond',
]);

/**
 * **One mark for figures read on two questions**: the weaker answer. A page
 * showing figures from two questions is confirmed only when both are, and a
 * contradiction on either is the page's; still asking (`null`) while either
 * is, so a mark never claims the half it has not heard.
 */
export function weakest(...answers: Array<Confirmation | null>): Confirmation | null {
    if (answers.includes('contradicted')) return 'contradicted';
    if (answers.includes(null)) return null;
    return answers.includes('unconfirmed') ? 'unconfirmed' : 'confirmed';
}

/** A member's support listing, both directions: whom their sales pay and who
 *  pays them, with each share. */
export const supportFigures = fields(['beneficiaries', 'supporters']);

/** A member's own record — what they owe and are owed, and when. */
export function recordFigures(m: any): string | null {
    if (!m || m.error !== undefined || !Array.isArray(m.owes) || !Array.isArray(m.owed)) return null;
    const rows = (list: ContractView[]) => [...list].sort((a, b) => a.id - b.id).map(contractFigures);
    return JSON.stringify([m.debt, rows(m.owes), rows(m.owed)]);
}

/** What Network status shows, less what differs between honest nodes (the
 *  height, the node's own index, mempool and peers, the commitment itself). */
export const networkFigures = fields([
    'chain_id',
    'epoch',
    'members',
    'active_members',
    'external_seed',
    'covered_credit',
    'utilisation',
    'seed_headroom',
    'uncovered_obligations',
    'contracts_paid',
    'contracts_cured',
    'members_in_default',
    'contracts_open',
    'validators',
    'cover_horizon_epochs',
    'min_maturity_epochs',
    'dust',
    'v_base',
]);
/** The terms a trade form reads off the network. */
export const termsFigures = fields(['chain_id', 'epoch', 'cover_horizon_epochs', 'min_maturity_epochs', 'dust']);
/** The protocol stamp the drawer shows beside the app's version, with the
 *  chain it is stamped on. */
export const protocolFigures = fields(['chain_id', 'protocol']);
/**
 * **The corridors as the wallet acts on them**: each row's partner, its row,
 * whether it is open and the rate a mirror pays here, in the ledger's order.
 * Not `partner_rate_ppb` nor `partner_forwarding`, the partner's rate and dial
 * as one node last saw them, which two honest nodes may serve differently and
 * which no screen acts on as the ledger's.
 */
export function corridorFigures(body: any): string | null {
    if (!Array.isArray(body)) return null;
    const rows = body.map((c) => (c && typeof c === 'object' ? [c.partner, c.row, c.status, c.rate_ppb] : null));
    return rows.some((r) => r === null || r.some((x) => x === undefined)) ? null : JSON.stringify(rows);
}
/** A view compared whole: the governed parameters, the proposals. */
export function wholeFigures(body: any): string | null {
    return body && typeof body === 'object' && body.error === undefined ? JSON.stringify(body) : null;
}

/**
 * A mismatch is a STRIKE, not a verdict (`node.ts::STRIKES`). The screen is
 * filled by the last poll and the validators are asked after it; a trade
 * committed in between, or two honest nodes a block apart, disagree for a
 * second and then agree. So a node is called a liar only when what it shows
 * differs from one signed value `STRIKES` times, at least `STRIKE_GAP_MS`
 * apart.
 */
export { STRIKES, STRIKE_GAP_MS };
const strikes = new Map<string, { value: string; count: number; at: number }>();

/**
 * What to do about the reading node once it is caught: stop reading from it
 * and say so (`node.ts::distrust`). Injected so the rule is testable without
 * a network; `wire` sets the real one.
 */
let onLiar: (url: string, path: string) => void = () => {};
export function onContradiction(act: (url: string, path: string) => void): void {
    onLiar = act;
}

/**
 * **A node that is behind has not lied.** The screen's figures are the
 * reading node's at the height it last reported (`networkView.height`); when
 * that is more than `HEIGHT_WINDOW` below the height the validators' answers
 * were read at, its figures differ from theirs because they are old, and a
 * difference is unconfirmed, not a strike — or a node restarted and catching
 * up would be read from no more, on this device, until the member said
 * otherwise by hand.
 *
 * For `LAG_GRACE_MS` per node, and then strikes count again. The height is the
 * node's own word, so a node that misreported and always claimed to be behind
 * would otherwise never be caught; one behind for longer than this is not
 * serving the ledger as it stands either way.
 */
export const LAG_GRACE_MS = 5 * 60_000;
const lagSince = new Map<string, number>();

function ask(key: string, path: string, figures: Figures, displayed: unknown, signed: boolean, now: number): Promise<Confirmation> {
    const shown = figures(displayed);
    if (shown === null) {
        console.warn(`[confirm] ${key} not confirmed: the figures on screen are incomplete (an anonymous or partial read)`);
        return Promise.resolve('unconfirmed');
    }
    const me = get(currentActorId);
    // Per chain and per member: what a node serves about a member depends on
    // who asks, and an answer on one network says nothing about another.
    key = `${get(viewerChain)}|${me}|${key}`;
    const hit = cache.get(key);
    if (hit && hit.shown === shown && now - hit.at < CONFIRM_TTL_MS) return hit.result;
    const base = get(activeBase);
    // The height the figures on screen were served at, taken with them.
    const shownAt = get(networkView)?.height;
    let reference: number | null = null;
    const result = confirmedRead(
        get(networkNodes),
        path,
        get(viewerChain),
        figures,
        (a, b) => a === b,
        (url) => {
            if (!signed) return null;
            if (me === null) return undefined;
            // Every node, the reading one included, is asked exactly as the
            // screen asks: a credential signed for this read alone, so no
            // node can tell this read from the ones it fills the screen with.
            return memberCredential(me, 'GET', path, undefined, url);
        },
        (why) => console.warn(`[confirm] ${key.split('|').slice(2).join('|')} not confirmed: ${why}`),
        (height) => (reference = height),
    ).then((value): Confirmation => {
        if (value === null) return 'unconfirmed';
        if (value === shown) {
            strikes.delete(key);
            lagSince.delete(base);
            return 'confirmed';
        }
        const behind = reference !== null && typeof shownAt === 'number' && shownAt < reference - HEIGHT_WINDOW;
        if (!behind) lagSince.delete(base);
        else {
            const since = lagSince.get(base) ?? now;
            lagSince.set(base, since);
            if (now - since < LAG_GRACE_MS) {
                console.warn(
                    `[confirm] ${key.split('|').slice(2).join('|')} not confirmed: the reading node is at height ${shownAt}, ` +
                        `${reference! - shownAt!} behind the validators; behind is not a strike`,
                );
                void refresh();
                cache.delete(key);
                return 'unconfirmed';
            }
        }
        const prior = strikes.get(key);
        const count = prior && prior.value === value ? (now - prior.at >= STRIKE_GAP_MS ? prior.count + 1 : prior.count) : 1;
        strikes.set(key, { value, count, at: prior && prior.value === value && count === prior.count ? prior.at : now });
        if (count < STRIKES) {
            // Most likely a screen a block behind: read it again, and ask
            // again sooner than the window would.
            console.warn(`[confirm] ${key.split('|').slice(2).join('|')} differs from the validators' value (strike ${count} of ${STRIKES}); reading again`);
            void refresh();
            cache.delete(key);
            return 'unconfirmed';
        }
        strikes.delete(key);
        onLiar(base, path);
        return 'contradicted';
    });
    cache.set(key, { at: now, shown, result });
    return result;
}

const MEMBER = {
    risk: riskFigures,
    row: rowFigures,
    standing: standingFigures,
    record: recordFigures,
    support: supportFigures,
} as const;
const PUBLIC = {
    network: ['/network', networkFigures],
    terms: ['/network', termsFigures],
    params: ['/params', wholeFigures],
    proposals: ['/proposals', wholeFigures],
    protocol: ['/network', protocolFigures],
    corridors: ['/corridors', corridorFigures],
} as const;

/**
 * Confirm what a screen shows of `/member/<id>` — `displayed` is the object it
 * renders from. Read with this member's credential, since what a node serves
 * about a member depends on who asks. Cached per question and per shown value
 * for `CONFIRM_TTL_MS`, so a screen may ask on every render.
 */
export function confirmMember(kind: keyof typeof MEMBER, id: number, displayed: unknown, now = Date.now()): Promise<Confirmation> {
    return ask(`${kind}:${id}`, `/member/${id}`, MEMBER[kind], displayed, true, now);
}

/**
 * **Is the address a screen shows for account `id` the one the validators
 * signed?** `displayed` is `{ id, address }` as the node's list serves it. A
 * request names its counterparty by id and the screen names it by that
 * address, so a node that listed the real seller's address on an accomplice's
 * row has the member pay the accomplice; only what the validators signed
 * binds the two. Read with this member's credential where there is one, and
 * without it for a device with no account yet (a newcomer's first purchase),
 * since an id and its address are public.
 *
 * **An account the validators named is kept** (`named.ts`), at the address
 * shown, so the device can still trade with it while no node answers.
 */
export function confirmIdentity(id: number, displayed: unknown, now = Date.now()): Promise<Confirmation> {
    const result = ask(`identity:${id}`, `/member/${id}`, identityFigures, displayed, get(currentActorId) !== null, now);
    // Kept on the side: an answer the device fails to keep costs it only
    // that account offline, never the confirmation itself.
    void result
        .then((c) => {
            if (namedByValidators(c)) recordNamed(id, (displayed as { address?: string | null } | null)?.address);
        })
        .catch(() => {});
    return result;
}

/**
 * **Whether an account is named by the validators, as a signature asks it**:
 * their word (`confirmed`), or nobody's on a network where nothing can ever
 * confirm (`node.ts::confirmable`), where the reading node's word is every
 * figure there is. Still asking (`null`) or unconfirmed is not named.
 */
export function namedByValidators(c: Confirmation | null): boolean {
    return c === 'confirmed' || !confirmable();
}

/** Confirm what a screen shows of a view that is the same for every caller. */
export function confirmPublic(kind: keyof typeof PUBLIC, displayed: unknown, now = Date.now()): Promise<Confirmation> {
    const [path, figures] = PUBLIC[kind];
    return ask(kind, path, figures, displayed, false, now);
}

