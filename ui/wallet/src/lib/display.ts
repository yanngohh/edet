/**
 * Member display identity: wallet-like hex addresses + local nicknames.
 *
 * On the ledger a member is a numeric account id, local to one community; the
 * node derives a `0x…` address for each member from their KEY and from nothing
 * else, because an id is dense and per-community — id 7 here and id 7 there are
 * different people, so an address derived from one resolves, in the other
 * community, to somebody else.
 *
 * **An address therefore does NOT survive a guardian rotation.** The old
 * derivation used the admission attestation and did; attestations went with
 * admission, and nothing is left that is both immutable and globally unique to
 * hang it on. A member who rotates must be re-scanned, exactly as if they had
 * moved. This module is the one place that decides how a member is shown:
 *
 *   nickname (local, this device only)  >  short address  >  #id fallback
 *
 * The address is the members list's. Where no list was read since the app
 * opened — it opened with no node answering, or before the first answer — it
 * is the one the validators named to this device for that account
 * (`named.ts::namedAddress`), so an offline cold start names a counterparty
 * as an online read would; `#id` is left for an account this device was never
 * told about.
 *
 * Lives apart from actors.ts/node.ts because it needs both (nicknames +
 * the polled members list) and those two must not import each other both
 * ways.
 */

import { derived, get } from 'svelte/store';
import { _ } from 'svelte-i18n';

import { nicknames } from './names';
import { namedAddress } from './named';
import { membersList, myMember, paramsView } from './node';
import { MINOR, toMinor } from './repay';
import { corridorName } from './corridor';

/** "0x1a2b3c…9f0e" — the compact form used in chips and lists. */
export function shortAddress(addr: string | null | undefined): string | null {
    if (!addr) return null;
    return addr.length > 13 ? `${addr.slice(0, 8)}…${addr.slice(-4)}` : addr;
}

/** Reactive lookup: `$addressOf(id)` → full 0x address, or null for an id
 *  the list does not hold. Before any list is read, the address the
 *  validators named to this device for it (`named.ts::namedAddress`), or
 *  null where they named none. */
export const addressOf = derived([membersList, namedAddress], ([$members, $named]) => {
    const map = new Map<number, string | null>($members.map((m) => [m.id, m.address]));
    const listed = $members.length > 0;
    return (id: number | null | undefined): string | null =>
        id === null || id === undefined ? null : listed ? (map.get(id) ?? null) : $named(id);
});

/**
 * The corridor each corridor row is the corridor to (`Member.corridor`), by
 * member id. A corridor row is a community's position toward another
 * community and never a person, so it is named for the community.
 */
export const corridorOf = derived(membersList, ($members) => {
    const map = new Map<number, string>();
    for (const m of $members) if (typeof m.corridor === 'string') map.set(m.id, m.corridor);
    return (id: number | null | undefined): string | null => (id === null || id === undefined ? null : (map.get(id) ?? null));
});

/** The name of a corridor row in the language chosen; English until one is. */
function corridorLabel(partner: string): string {
    try {
        return corridorName(partner, get(_));
    } catch {
        return `Corridor to ${partner}`;
    }
}

/** Reactive display-name lookup: `$memberName(id)`. A corridor row reads
 *  "Corridor to <partner>", never an address. */
export const memberName = derived(
    [nicknames, addressOf, corridorOf],
    ([$n, $addr, $corridor]) =>
        (id: number | null | undefined): string => {
            if (id === null || id === undefined) return '—';
            if ($n[id]) return $n[id];
            const partner = $corridor(id);
            if (partner !== null) return corridorLabel(partner);
            return shortAddress($addr(id)) ?? `#${id}`;
        },
);

/** Deterministic hue for a member (matches the identicon's address hash). */
export function memberHue(address: string | null, id: number): number {
    if (!address) return (((id ?? 0) + 1) * 2654435761) % 360;
    let h = 0x811c9dc5;
    for (let i = 0; i < address.length; i++) {
        h ^= address.charCodeAt(i);
        h = Math.imul(h, 0x01000193);
    }
    return (h >>> 0) % 360;
}

/**
 * The `SealAmounts` charter policy (governed param `SealAmounts` ≥ 0.5): is it
 * on for this ledger at all?
 *
 * **Sealing is per VIEWER, not global.** The node rounds an amount up to the
 * next power of two (`edet_kernel::bucket::pow2_bucket`, applied in
 * `edet_view::disclose::visible_amount`) only for a viewer who is not
 * entitled to the exact figure: a member reads their OWN row and every
 * contract they are party to exactly, and a validator reads everything
 * exactly. So this store answers "is the policy on", and whether a particular
 * figure on screen is rounded is `othersRounded` below plus who the figure is
 * about — never this alone. Marking a member's own capacity "≈" told them
 * their exact figure was a guess.
 */
export const amountsSealed = derived(paramsView, ($p) => {
    const p = $p?.governed.find((g) => g.key === 'SealAmounts');
    return (p?.value ?? 0) >= 0.5;
});

/**
 * **Is a figure about SOMEBODY ELSE rounded for this viewer?** True while the
 * policy is on and the viewer is not a validator. A figure about the viewer
 * themself, or on a contract they are party to, is exact whatever this says.
 */
export const othersRounded = derived([amountsSealed, myMember], ([$sealed, $me]) => $sealed && !($me?.is_validator ?? false));

/**
 * Is a contract's amount rounded for `viewer`? Exact for a party to it — and
 * a non-party is told nothing about who the parties are, so an absent
 * debtor/creditor is itself the sign the viewer is not one.
 */
export function contractRounded(
    c: { debtor?: number; creditor?: number },
    viewer: number | null,
    rounded: boolean,
): boolean {
    if (!rounded) return false;
    return viewer === null || (c.debtor !== viewer && c.creditor !== viewer);
}

/**
 * Render an amount, marking it "≈" when it is one this viewer is shown
 * rounded. `fmt` is the caller's existing number formatter (e.g.
 * `n.toFixed(2)`); `rounded` is the caller's answer for THIS figure
 * (`othersRounded` for another member's row, `contractRounded` for a
 * contract), never the bare policy.
 */
export function formatAmount(fmt: (n: number) => string, value: number, rounded: boolean): string {
    return rounded ? `≈ ${fmt(value)}` : fmt(value);
}

/**
 * **A member's debt, as one signed figure: `debt − balance`.** The wallet
 * shows where a member stands under one label, "Debt": a member who owes 80
 * reads 80.00, one the community owes 120 reads -120.00. Below zero is a
 * NEGATIVE DEBT, which is what the specification calls a positive balance:
 * the community owes the member, in kind. The ledger never holds both (a
 * receipt pays down what its receiver owes before anything is held), so the
 * figure is the debt itself or the balance negated.
 *
 * Sealing keeps that shape. The node rounds each of the two UP to a power of
 * two for a viewer not entitled to the exact figure, and a zero stays zero
 * (`edet_kernel::bucket::pow2_bucket`), so a rounded figure is the rounded
 * debt or the rounded balance negated: a bound on its size, marked "≈" like
 * every other rounded figure (`formatDebt`).
 *
 * Computed in minor units, so a view that broke the invariant would read as
 * the exact net of the two and never as an `f64` artefact. Presentation only:
 * the risk score and every rule keep reading `debt` and `balance` themselves.
 */
export function debtFigure(debt: number, balance: number): number {
    return (toMinor(debt) - toMinor(balance)) / MINOR;
}

/**
 * Render the debt figure: `fmt` is the caller's number formatter
 * (`formatNumber`, whose leading `-` is the sign of a negative debt in every
 * locale), `rounded` its answer for THIS member (`othersRounded` for another
 * member's row, false for one's own).
 */
export function formatDebt(fmt: (n: number) => string, debt: number, balance: number, rounded: boolean): string {
    return formatAmount(fmt, debtFigure(debt, balance), rounded);
}

/** How long a copy waits for the window to have focus back. */
const COPY_FOCUS_WAIT_MS = 3_000;

/**
 * Resolve once the document has focus, or after `ms`. A copy that follows a
 * system prompt (the screen lock before a backup is copied) runs while the
 * prompt's window is still closing: Android refuses the clipboard to a window
 * without focus ("Denying clipboard access … not in focus", walked on the
 * handset on 2026-10-06), and the copy failed with nothing said.
 */
export function whenFocused(ms: number = COPY_FOCUS_WAIT_MS): Promise<void> {
    if (typeof document === 'undefined' || typeof window === 'undefined' || document.hasFocus()) {
        return Promise.resolve();
    }
    return new Promise((resolve) => {
        const done = () => {
            window.removeEventListener('focus', done);
            clearTimeout(timer);
            resolve();
        };
        const timer = setTimeout(done, ms);
        window.addEventListener('focus', done);
    });
}

/** Copy text to the clipboard, best-effort (secure contexts + fallback),
 *  once the window has focus back (`whenFocused`). False when nothing was
 *  copied: the caller says so. */
export async function copyText(text: string): Promise<boolean> {
    await whenFocused();
    try {
        if (navigator.clipboard?.writeText) {
            await navigator.clipboard.writeText(text);
            return true;
        }
    } catch {
        // fall through to the legacy path
    }
    try {
        const ta = document.createElement('textarea');
        ta.value = text;
        ta.style.position = 'fixed';
        ta.style.opacity = '0';
        document.body.appendChild(ta);
        ta.select();
        const ok = document.execCommand('copy');
        ta.remove();
        return ok;
    } catch {
        return false;
    }
}
