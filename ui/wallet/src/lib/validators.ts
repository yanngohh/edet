/**
 * **Who holds each validator's power**, as the validators signed it.
 *
 * A validator set is a list of consensus keys and powers (`/network`'s
 * `validator_set`, a recovery request's set): what a member compares with what
 * was agreed is who holds the power, so each key is named by the member the
 * ledger registers it for, where a member's own row says so: `/member/<id>`
 * serves its `consensus_key`. The name is a figure like any other, so it is
 * believed only where validators holding more than a third of the known set's
 * power vouched for that row's key (`vouch.ts::confirmedRead`): a node that
 * named the assembler's hosts after members the community trusts would have
 * them signed for. A key no confirmed row names stays a key.
 *
 * Asked of the members a caller names (the ledger's validators, `/network`'s
 * `validators`), one confirmed read each, anonymous, kept per chain, set and
 * list so a screen that re-renders asks once.
 */
import type { SetMember } from './attest';
import { confirmedRead } from './vouch';

/** A set's validators with their share of the power and, where confirmed, the member holding each. */
export interface NamedValidator {
    key: string;
    power: number;
    /** `power` over the set's total, 0 to 1. */
    share: number;
    member: number | null;
}

/** Each validator of `set` with its share of the power, in the set's order. */
export function withShares(set: SetMember[], members: Map<string, number> = new Map()): NamedValidator[] {
    const total = set.reduce((n, m) => n + m.power, 0);
    return set.map((m) => ({
        key: m.key,
        power: m.power,
        share: total > 0 ? m.power / total : 0,
        member: members.get(m.key.toLowerCase()) ?? null,
    }));
}

const asked = new Map<string, Promise<Map<string, number>>>();

/**
 * The member each consensus key belongs to, among `candidates`, as the
 * validators of `chain` signed each candidate's row (`/member/<id>`'s
 * `consensus_key`, read of every node in `nodes`). Lowercase hex keys; a
 * candidate whose row no quorum vouched for, or that holds no key, names none.
 */
export function membersOfKeys(nodes: string[], chain: string, candidates: number[]): Promise<Map<string, number>> {
    const ids = [...new Set(candidates)].sort((a, b) => a - b);
    const cacheKey = `${chain}|${nodes.join(',')}|${ids.join(',')}`;
    const held = asked.get(cacheKey);
    if (held) return held;
    const reading = (async () => {
        const named = new Map<string, number>();
        const keys = await Promise.all(
            ids.map((id) =>
                confirmedRead<string>(
                    nodes,
                    `/member/${id}`,
                    chain,
                    (body) =>
                        body && body.id === id && typeof body.consensus_key === 'string' && /^[0-9a-f]{64}$/i.test(body.consensus_key)
                            ? body.consensus_key.toLowerCase()
                            : null,
                    (a, b) => a === b,
                ).catch(() => null),
            ),
        );
        ids.forEach((id, i) => {
            const key = keys[i];
            if (key) named.set(key, id);
        });
        return named;
    })();
    asked.set(cacheKey, reading);
    // A read that failed whole is not kept: the next screen asks again.
    reading.then((m) => {
        if (m.size === 0) asked.delete(cacheKey);
    });
    return reading;
}

/** Test hook: forget what was asked. */
export function forgetValidatorNames(): void {
    asked.clear();
}
