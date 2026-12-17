/**
 * **A node that never answers costs a sweep one deadline, not one a request.**
 * The acceptance rule decides one sweep at a time, and every dry run, signature
 * and decline waits `api::POOL_POST_TIMEOUT_MS` for its node, so a node that
 * took the connection and said nothing held the sweep that long times as many
 * requests as waited, and each poll began it again. Once a call to the node
 * runs out its deadline, the rest of the sweep's requests are not asked: they
 * are not claimed, so the next sweep decides them, and none is signed,
 * declined or dropped meanwhile. A failure that is not a silence (a 429 on a
 * busy box) leaves its own request for the next poll and the sweep goes on.
 *
 * The submission and the transport are the real ones, on a `fetch` that hangs,
 * so the deadline that counts is `postSealed`'s own, on a fake clock.
 *
 * Mutations that bite: drop the tally check from `sweep` (the first two cases
 * ask every request in turn); drop `poolDeadlines += 1` from `postSealed` (the
 * same); make the tally count every thrown call and not only a deadline (the
 * 429 case stops after its first request).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';
import { addMessages, init } from 'svelte-i18n';

import en from '../../locales/en.json';

const { SECRET } = vi.hoisted(() => ({ SECRET: new Uint8Array(32).fill(7) }));

vi.mock('../actors', async () => {
    const { writable } = await import('svelte/store');
    const own = (p: any) => typeof p === 'object' && p && 'Member' in p && p.Member === 1;
    return {
        currentActorId: writable<number | null>(1),
        keyring: writable({}),
        holdsSecret: (id: number) => id === 1,
        heldSecret: (id: number) => (id === 1 ? SECRET : null),
        heldSecretOfParty: (p: any) => (own(p) ? SECRET : null),
        holdsParty: (p: any) => own(p),
        secretOfParty: () => SECRET,
        setNickname: () => {},
    };
});

vi.mock('../background', () => ({ notifySigned: vi.fn(async () => {}) }));
vi.mock('../corroborate', () => ({ corroborate: vi.fn(async () => true) }));

// A signature asks for a poll a moment on (`refreshSoon`), which would read
// the node this test makes hang.
vi.mock('../node', async () => {
    const actual = await vi.importActual<typeof import('../node')>('../node');
    return { ...actual, refreshSoon: () => {} };
});

import { currentActorId } from '../actors';
import { POOL_POST_TIMEOUT_MS, type MemberSummary, type PendingEntryView, type Tx } from '../api';
import { autoDecisions, startAcceptance, stopAcceptance } from '../autosign';
import {
    customChainId,
    customNodeUrl,
    customValidatorSet,
    firstLoadDone,
    membersList,
    myMember,
    networkId,
    networkView,
    nodeUp,
    paramsView,
    pendingView,
} from '../node';
import { acceptancePolicy, DEFAULT_POLICY, setPolicy } from '../policy';
import { resetPricing } from '../pricing';
import { derivePublicKey } from '../crypto';
import { toHex, txDigestLocal } from '../txdigest';

addMessages('en', en as never);
init({ fallbackLocale: 'en', initialLocale: 'en' });

const CHAIN = 'edet-dev';
const NOT_AFTER = 130;
const KEY1 = toHex(Uint8Array.from(derivePublicKey(SECRET)));

const member = (id: number): MemberSummary =>
    ({
        id,
        address: `0x${String(id).repeat(40).slice(0, 40)}`,
        keys: [id === 1 ? KEY1 : 'aa'.repeat(32)],
        status: 'active',
        capacity: 4950,
        backing: 5000,
        debt: 50,
        balance: 0,
        open_default: 0,
        d_in: 80,
        d_out: 80,
    }) as MemberSummary;

/** Purchases member 2 makes from me (member 1): the rule grants the credit. */
const requests = (n: number): PendingEntryView[] =>
    Array.from({ length: n }, (_, i) => {
        const tx = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30 + i, maturity_epochs: 30, arb: null } } as unknown as Tx;
        const nonce = Array.from({ length: 16 }, (_, j) => (j === 0 ? i + 1 : 0));
        return {
            digest: toHex(txDigestLocal(CHAIN, tx, nonce, NOT_AFTER)),
            tx: tx as unknown as Record<string, unknown>,
            nonce,
            not_after_epoch: NOT_AFTER,
            required: [{ Member: 1 }, { Member: 2 }],
            min_sigs: 2,
            signed_by: [{ Member: 2 }],
            initiator: 2,
            created_secs: 0,
        } as PendingEntryView;
    });

/** What each path does: answer, hang for ever, or refuse (a 429). */
type Behaviour = 'answer' | 'hang' | 'refuse';
let behaviour: Record<string, Behaviour> = {};
let asked: string[] = [];

function respond(body: unknown, status = 200): Response {
    return { ok: status === 200, status, headers: new Headers(), json: async () => body } as unknown as Response;
}

beforeEach(() => {
    vi.useFakeTimers();
    window.localStorage.clear();
    behaviour = {};
    asked = [];
    vi.stubGlobal(
        'fetch',
        vi.fn((url: string, init?: RequestInit) => {
            const path = new URL(url).pathname;
            if (init?.method === 'POST') asked.push(path);
            const how = behaviour[path] ?? 'answer';
            if (how === 'hang') return new Promise<Response>(() => {});
            if (how === 'refuse') return Promise.resolve(respond({}, 429));
            return Promise.resolve(respond(path === '/tx/check' ? { ok: true } : { ok: true, completed: false }));
        }),
    );
    // A network that expects no validator set, so a submission goes out in the
    // clear and the transport under test is the whole of what is between.
    networkId.set('custom');
    customNodeUrl.set('http://a.test');
    customChainId.set(CHAIN);
    customValidatorSet.set('');
    networkView.set({ chain_id: CHAIN, epoch: 100, cover_horizon_epochs: 365, min_maturity_epochs: 30, dust: 0.01 } as never);
    currentActorId.set(1);
    membersList.set([member(1), member(2)]);
    paramsView.set({ governed: [{ key: 'RiskK', value: 0.75, min: 0.25, max: 5, last_amend_epoch: null }] } as never);
    myMember.set({ id: 1, is_validator: false, owed: [], owes: [] } as never);
    autoDecisions.set([]);
    pendingView.set(null);
    setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000 });
    resetPricing();
    firstLoadDone.set(true);
    nodeUp.set(true);
});

afterEach(() => {
    stopAcceptance();
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
});

const poll = (entries: PendingEntryView[]) => pendingView.set({ awaiting_me: entries, mine: [] } as never);
const count = (path: string) => asked.filter((p) => p === path).length;

describe('a node that never answers the dry run', () => {
    it('is waited for once a sweep, and every request is still there for the next', async () => {
        const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
        const entries = requests(5);
        behaviour = { '/tx/check': 'hang' };
        startAcceptance();
        poll(entries);

        // Just past the first request's deadline: the old sweep is on its second.
        await vi.advanceTimersByTimeAsync(POOL_POST_TIMEOUT_MS + 1);
        expect(count('/tx/check')).toBe(1);
        // And well past the five a request-by-request wait would take.
        await vi.advanceTimersByTimeAsync(5 * POOL_POST_TIMEOUT_MS);
        expect(count('/tx/check')).toBe(1);
        // None was signed, declined or dropped.
        expect(count('/pending/sign')).toBe(0);
        expect(count('/pending/decline')).toBe(0);
        expect(get(autoDecisions)).toEqual([]);
        expect(get(pendingView)?.awaiting_me).toHaveLength(5);
        // The silence is said once, with how many wait (the first among them).
        const said = warn.mock.calls.map((c) => String(c[0])).filter((l) => l.includes('did not answer in time'));
        expect(said).toHaveLength(1);
        expect(said[0]).toContain('5 undecided request(s)');

        // The next poll, the node answering: the five are decided, the first among them.
        behaviour = {};
        poll(entries);
        await vi.advanceTimersByTimeAsync(10);
        expect(count('/pending/sign')).toBe(5);
    });
});

describe('a node that answers the dry run and never the signature', () => {
    it('is waited for once a sweep too, and the requests it was not asked about are left', async () => {
        vi.spyOn(console, 'warn').mockImplementation(() => {});
        const entries = requests(4);
        behaviour = { '/pending/sign': 'hang' };
        startAcceptance();
        poll(entries);

        await vi.advanceTimersByTimeAsync(4 * POOL_POST_TIMEOUT_MS);
        // The first request's signature ran out its deadline; nobody else's was asked.
        expect(count('/pending/sign')).toBe(1);
        expect(count('/tx/check')).toBe(1);

        behaviour = {};
        poll(entries);
        await vi.advanceTimersByTimeAsync(10);
        // The three left are signed; the one whose signature timed out is the
        // member's to sign, as it was (`sweep` does not ask it again).
        expect(count('/pending/sign')).toBe(1 + 3);
    });
});

describe('a node that refuses a dry run', () => {
    it('leaves that request for the next poll and goes on with the others, as it did', async () => {
        const entries = requests(3);
        behaviour = { '/tx/check': 'refuse' };
        startAcceptance();
        poll(entries);
        await vi.advanceTimersByTimeAsync(10);
        expect(count('/tx/check')).toBe(3);
        expect(count('/pending/sign')).toBe(0);

        behaviour = {};
        poll(entries);
        await vi.advanceTimersByTimeAsync(10);
        expect(count('/pending/sign')).toBe(3);
        expect(get(acceptancePolicy).auto).toBe(true);
    });
});
