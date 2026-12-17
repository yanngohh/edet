/**
 * **The window refuses screenshots where a secret is on it, and nowhere else
 * the member is looking.** On Android the window is `FLAG_SECURE` — no
 * screenshot, no recording — while a recovery phrase or a backup is on screen,
 * and whenever the app is away, so the recents thumbnail shows nothing
 * (`MainActivity`, `BackgroundPlugin.secureWindow`). Everywhere else a member
 * may capture what is theirs: a pay QR sent as a picture is how a stall takes
 * a payment from a buyer who is not standing in front of it.
 *
 * A screen that shows a secret holds the flag under its own name while it is
 * up (`secureScreen(key, true)`), and lets it go when it is gone; the window is
 * secure while any screen holds it. The native side starts secure and stays
 * so until the page says otherwise (`syncSecureWindow` at start), so a page
 * that never reaches it, or a call that fails, leaves the window secure.
 */
import { invoke } from '@tauri-apps/api/core';

import { isTauriAndroid, withTimeout } from '../common/vault';

/** How long the native side may take to set the flag. A hang is not an error
 *  a `catch` can see, so the call is bounded. */
const IPC_TIMEOUT_MS = 5_000;

/** The screens holding the flag now. */
const held = new Set<string>();
/** What the native side was last told, or null when not yet (or the last call
 *  failed, so the next one repeats it). */
let told: boolean | null = null;
/** Calls run one after another, each sending the state as it then stands, so
 *  a quick show-and-hide ends where the screens did. */
let queue: Promise<void> = Promise.resolve();

/** Whether a screen holds the flag. */
export function secureHeld(): boolean {
    return held.size > 0;
}

function sync(): Promise<void> {
    queue = queue.then(async () => {
        if (!isTauriAndroid()) return;
        const want = held.size > 0;
        if (told === want) return;
        try {
            await withTimeout(invoke('background_secure_window', { on: want }), IPC_TIMEOUT_MS, 'background_secure_window');
            told = want;
        } catch (e) {
            told = null;
            console.warn('[secure-window] the window keeps its flag as it was', e);
        }
    });
    return queue;
}

/**
 * **Hold the flag under `key` while a secret is on screen** (`on`), or let it
 * go. Resolves once the native side has been told, so a screen that awaits it
 * before it shows the secret shows it on a secure window.
 */
export function secureScreen(key: string, on: boolean): Promise<void> {
    if (on) held.add(key);
    else held.delete(key);
    return sync();
}

/** Tell the native side what the page shows at start: an ordinary screen,
 *  unless one already holds the flag. */
export function syncSecureWindow(): Promise<void> {
    return sync();
}

/** Test hook. */
export function resetSecureWindowForTests(): void {
    held.clear();
    told = null;
    queue = Promise.resolve();
}
