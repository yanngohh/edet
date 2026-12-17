/**
 * **An unattended decision is taken on the validators' word, not one node's.**
 *
 * Every figure the wallet shows is what the node it reads from answered, and
 * comparing state commitments across nodes does not change that: a node can
 * report the very commitment every other node reports and still serve a row of
 * its own invention. In the acceptance rule that is a grant of credit nobody
 * looked at — an inflated backing signs a buyer the ledger would score at the
 * ceiling, a longer horizon signs a term that books uncovered.
 *
 * So before the rule acts, the question it answered on the reading node's
 * figures is put to EVERY declared node, the reading node included, each read
 * with this member's own signed credential and a nonce, and each answer signed
 * by the validator whose node gave it (`attest.ts`). The rule acts when
 * validators holding more than a third of the known set's power vouched for
 * readings that lead to the same decision. Fewer than a third of the power is
 * byzantine — the assumption consensus already makes — so a declared set that
 * lies together can no longer pass a figure off, however many nodes it runs;
 * what it can still do is stay silent, which leaves the request for the member.
 *
 * With no usable validator set (none declared for a network the member does
 * not run, or one nobody has re-confirmed for a month) nothing is confirmed
 * and the rule acts on nothing: the copy says so beside the switch.
 */

import { get } from 'svelte/store';

import type * as api from './api';
import type { Reading } from './autosign';
import { quorumValue, type Vouched } from './attest';
import { memberCredential, viewerChain } from './viewer';
import { usableSet, vouchedGet } from './vouch';

/** A node's reading, and the validator that vouched for all four reads of it
 *  (at the lowest height among them). A node on another chain is a node whose
 *  answer counts for nothing. */
export type Answer = { reading: Reading; key: string; height: number } | 'foreign' | null;

/**
 * Everything the decision reads, as one node answers it for this member:
 * four vouched reads, each signed for its own path. A reading counts only when
 * one validator signed all four — a mix is not any validator's statement.
 */
export async function readingAt(base: string, me: number, debtor: number): Promise<Answer> {
    const chain = get(viewerChain);
    if (!chain) return null;
    const paths = ['/network', '/params', `/member/${debtor}`, `/member/${me}`];
    try {
        const net = await vouchedGet<api.NetworkView>(base, paths[0], chain);
        if (net.body.chain_id !== chain) return 'foreign';
        const credentials = paths.slice(1).map((p) => memberCredential(me, 'GET', p, undefined, base));
        if (credentials.some((c) => c === undefined)) return null;
        const [params, row, book] = await Promise.all([
            vouchedGet<api.ParamsView>(base, paths[1], chain, credentials[0]),
            vouchedGet<api.MemberDetail & { error?: string }>(base, paths[2], chain, credentials[1]),
            vouchedGet<api.MemberDetail & { error?: string }>(base, paths[3], chain, credentials[2]),
        ]);
        const vouches = [net, params, row, book].map((a) => a.vouch);
        if (vouches.some((v) => v === null) || new Set(vouches.map((v) => v!.key)).size !== 1) return null;
        return {
            key: vouches[0]!.key,
            height: Math.min(...vouches.map((v) => v!.height)),
            reading: {
                net: net.body,
                params: params.body,
                // An unknown member is `{ error }`, a 200: no row, which the
                // decision reads as "score nothing".
                row: row.body.error !== undefined ? null : row.body,
                book: book.body.error !== undefined ? null : book.body,
            },
        };
    } catch {
        return null;
    }
}

/**
 * Did validators holding more than a third of the known set vouch for
 * readings on which the decision comes out the same? `agrees` is the decision
 * re-run on one reading.
 *
 * `nodes` is the network's DECLARED set (`networks.ts`), never a list the node
 * supplied, and the reading node is among them: its signature counts for its
 * validator's power like any other, and no more.
 */
export async function corroborate(
    nodes: string[],
    me: number,
    debtor: number,
    agrees: (reading: Reading) => boolean,
    read: (url: string, me: number, debtor: number) => Promise<Answer> = readingAt,
): Promise<boolean> {
    const set = usableSet(get(viewerChain));
    if (!set || nodes.length === 0) return false;
    const answers = await Promise.all(nodes.map((url) => read(url, me, debtor).catch(() => null)));
    const vouched: Vouched<boolean>[] = [];
    for (const a of answers) {
        if (a === null || a === 'foreign') continue;
        vouched.push({ key: a.key, height: a.height, value: agrees(a.reading) });
    }
    return quorumValue(vouched, set.set, (a, b) => a === b) === true;
}
