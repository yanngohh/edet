/**
 * **Requests this device has signed or declined that the pool still lists.**
 *
 * The node takes a signature at once, and the request leaves the list at the
 * next poll. In between, a card whose buttons came back reads as a tap that
 * did nothing — and a second tap signs again. So a request stays "settling"
 * until the list stops naming it, and at most `timeoutMs`, so a poll that
 * never answers cannot hold a spinner for ever.
 */
import { get, writable } from 'svelte/store';

export function createSettling(timeoutMs = 30_000) {
    const store = writable<ReadonlySet<string>>(new Set());
    const drop = (digest: string) => {
        const now = get(store);
        if (!now.has(digest)) return;
        const next = new Set(now);
        next.delete(digest);
        store.set(next);
    };
    return {
        subscribe: store.subscribe,
        /** Begin waiting for `digest` to leave the list. */
        add(digest: string): void {
            store.set(new Set(get(store)).add(digest));
            setTimeout(() => drop(digest), timeoutMs);
        },
        /** The list as it is now: whatever it no longer names has settled. */
        prune(listed: readonly string[]): void {
            const now = get(store);
            for (const digest of now) if (!listed.includes(digest)) drop(digest);
        },
    };
}
