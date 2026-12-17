/**
 * **The client's content policy lets the page reach Tauri's IPC.**
 *
 * `connect-src *` matches http(s) and ws(s), never a custom scheme, so without
 * `ipc:` the page cannot fetch Tauri's IPC protocol on Linux (`ipc://localhost`)
 * and every call silently falls back to JSON messages: raw bytes then arrive as
 * an array of numbers. Android's IPC is `http://ipc.localhost`, named too.
 *
 * Mutation that bites: drop `ipc:` or `http://ipc.localhost` from the policy in
 * `src-tauri/tauri.conf.json`.
 */
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const CONF = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', '..', '..', 'src-tauri', 'tauri.conf.json');

function directive(policy: string, name: string): string[] {
    const found = policy
        .split(';')
        .map((d) => d.trim().split(/\s+/))
        .find((words) => words[0] === name);
    return found ? found.slice(1) : [];
}

describe("the client's content policy", () => {
    it("lets the page connect to Tauri's IPC on every platform", () => {
        const policy: string = JSON.parse(readFileSync(CONF, 'utf8')).app.security.csp;
        expect(directive(policy, 'connect-src')).toEqual(expect.arrayContaining(['ipc:', 'http://ipc.localhost']));
    });
});
