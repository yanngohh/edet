/**
 * **Reads under the node's read budget.**
 *
 * A node answers 429 once one address has spent its read budget, and a
 * wallet's poll is several reads from one address. On a busy rig (several
 * wallets and a corridor service behind one loopback address) one read of a
 * poll meets the limit while the others answered; before this, one 429 failed
 * the whole poll (`Promise.all`), nothing of it landed, and a member's queue
 * read stale for minutes. So a refused read is retried once after the bucket
 * had time to refill, and the reads a poll can do without are read on their
 * own: what answered lands, what did not keeps its last value (`lib/node.ts`).
 */

/** How long the bucket is given to refill before the one retry. */
export const BUDGET_RETRY_MS = 400;

/** `true` for the error `api.read` throws on a 429: `<path>: 429`. */
export function isBudgetRefusal(e: unknown): boolean {
    return /: 429$/.test(String(e));
}

const pause = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/** `read()`, tried again once after `waitMs` when the node refused it for its budget; any other failure is thrown as it came. */
export async function budgeted<T>(read: () => Promise<T>, waitMs = BUDGET_RETRY_MS, sleep: (ms: number) => Promise<void> = pause): Promise<T> {
    try {
        return await read();
    } catch (e) {
        if (!isBudgetRefusal(e)) throw e;
        await sleep(waitMs);
        return read();
    }
}

/** A read the poll can do without: its answer, or `undefined` when it failed after the budget retry, said once in the console. */
export async function optional<T>(read: () => Promise<T>, waitMs = BUDGET_RETRY_MS, sleep: (ms: number) => Promise<void> = pause): Promise<T | undefined> {
    try {
        return await budgeted(read, waitMs, sleep);
    } catch (e) {
        console.warn('[poll] a read failed; its last answer stands', e);
        return undefined;
    }
}
