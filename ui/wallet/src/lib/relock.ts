/**
 * **A vault opened under a passphrase shuts again when nobody is looking and
 * nothing is deciding.**
 *
 * The passphrase is asked once, at boot, and the ring it opens lives in
 * memory from then on (`actors.ts`): that is what lets the acceptance rule
 * keep signing while the member looks elsewhere, and it is the one reason to
 * keep an open vault open. With the rule off, an app left running behind the
 * member is a signer for every identity it holds, for days, to whoever picks
 * up the device unlocked. So, with a passphrase set and the rule not armed,
 * the vault shuts `RELOCK_AFTER_MS` after the page goes away, and what the
 * member meets next is the unlock screen; coming back sooner cancels it, and
 * coming back later shuts it at once, however long the page's timers slept.
 * Under an armed rule no timer locks a running vault (`background.ts` says
 * why), and a vault with no passphrase has nothing to shut. The member can
 * shut it at any time from Settings (`edet/AccountActions.svelte`, `relockNow`).
 *
 * Shutting forgets the ring in memory and the passphrase half of the key; the
 * vault on disk is untouched, and the next unlock opens it again.
 */
import { get } from 'svelte/store';

import { lock, lockState } from '../common/vault';
import { currentActorId, dropRing } from './actors';
import { armState, isAway } from './background';
import { networkView } from './node';
import { acceptancePolicy } from './policy';

/** How long the page may be away, with the rule off, before the vault shuts. */
export const RELOCK_AFTER_MS = 5 * 60_000;

let timer: ReturnType<typeof setTimeout> | null = null;
let unsubscribers: Array<() => void> = [];
let listening = false;
/**
 * **Since when the vault has been due to shut**, or null while it is not: the
 * moment the page went away with a passphrase entered and the rule off.
 *
 * The deadline is a TIME, read against the clock at every wake-up, and not
 * only a timer: a page away is a page whose timers the platform stops (the
 * WebView is paused; a hidden page's timers stop within minutes), so a five-minute timer set as the member pockets the phone is
 * still pending twenty minutes later. And the page comes back in an order
 * nothing here chooses: `MainActivity.onResume` resumes the WebView before it
 * says the app is back, so the first event the page hears still reads away.
 * Re-arming a fresh timer on that event, as a timer alone does, would hand the
 * open vault to whoever woke the phone.
 */
let dueSince: number | null = null;

/** Whether an open vault is on its way to shutting right now. */
export function relockDue(): boolean {
    const lockedState = get(lockState);
    if (lockedState !== 'unlocked') return false;
    if (!isAway()) return false;
    return armState(get(acceptancePolicy), get(currentActorId), lockedState) !== 'armed';
}

/** Shut the vault now: the ring in memory first, then the key half that opened it. */
export function relockNow(): void {
    dropRing();
    lock();
}

function cancel(): void {
    if (timer !== null) {
        clearTimeout(timer);
        timer = null;
    }
}

/**
 * **Every wake-up, tick and change asks the same thing**: has the vault been
 * due for `RELOCK_AFTER_MS` by the clock? Then it shuts, whatever the page
 * reads now — a page just back from twenty minutes away is not away, and it
 * is exactly the page that must shut. Otherwise the due time is kept or
 * dropped, and a timer is armed for the rest of it, for a page whose timers
 * do run.
 *
 * The rule armed meanwhile keeps it open: arming is a choice made in front of
 * the app, it clears the due time, and the deadline is asked again with it.
 */
function check(): void {
    const state = get(lockState);
    if (state !== 'unlocked') {
        dueSince = null;
        cancel();
        return;
    }
    const now = Date.now();
    const armed = armState(get(acceptancePolicy), get(currentActorId), state) === 'armed';
    if (dueSince !== null && !armed && now - dueSince >= RELOCK_AFTER_MS) {
        dueSince = null;
        cancel();
        relockNow();
        return;
    }
    if (!relockDue()) {
        dueSince = null;
        cancel();
        return;
    }
    if (dueSince === null) dueSince = now;
    cancel();
    timer = setTimeout(
        () => {
            timer = null;
            check();
        },
        Math.max(0, dueSince + RELOCK_AFTER_MS - now),
    );
}

/**
 * Watch the page's visibility, the rule and the vault, once the vault has
 * opened. Idempotent. Every way the page can learn it is running again is a
 * wake-up: the document's visibility, the native side's away flag, focus,
 * a page shown or resumed from the back-forward cache or a freeze, and each
 * poll's answer.
 */
const WINDOW_EVENTS = ['edet-away', 'focus', 'pageshow'] as const;
const DOCUMENT_EVENTS = ['visibilitychange', 'resume'] as const;

export function startRelock(): void {
    if (listening) return;
    listening = true;
    for (const e of DOCUMENT_EVENTS) document.addEventListener(e, check);
    for (const e of WINDOW_EVENTS) window.addEventListener(e, check);
    unsubscribers = [
        acceptancePolicy.subscribe(check),
        currentActorId.subscribe(check),
        lockState.subscribe(check),
        networkView.subscribe(check),
    ];
    check();
}

export function stopRelock(): void {
    if (!listening) return;
    listening = false;
    for (const e of DOCUMENT_EVENTS) document.removeEventListener(e, check);
    for (const e of WINDOW_EVENTS) window.removeEventListener(e, check);
    for (const u of unsubscribers) u();
    unsubscribers = [];
    dueSince = null;
    cancel();
}
