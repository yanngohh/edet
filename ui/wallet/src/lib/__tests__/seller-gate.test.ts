/**
 * **A purchase is signed only for a seller the validators named, and an answer
 * nobody asked for is a no.** The gate was opt-in: `requireConfirmedSeller`
 * refused `sellerConfirmed === false` and let `undefined` through ("absent says
 * nothing"), so a builder that forgot the field signed for a seller only the
 * reading node had named. It now fails closed for a purchase on every door that
 * signs one:
 *
 * - `send` of a purchase plan (the form's record);
 * - `composeOffer` (a keyed buyer's code);
 * - `signPending` and `signPendingAsKey` of a request that has the signer PAY a
 *   member, which the seller opened and the signer did not (the inbox).
 *
 * A plan that is not a purchase has no seller to look up, and a request the
 * signer is the seller of (the acceptance rule's) has no seller to name.
 *
 * Mutations that bite: `requireConfirmedSeller` reads `=== false` for a
 * purchase again (the undefined cases sign); drop its call from `composeOffer`
 * (the offer case signs); drop it from `signPending` or `signPendingAsKey`
 * (their refusals sign); make `tx.sale` copy the field as given (the builder
 * case reads `undefined`); drop `sellerConfirmed` from a `tx.sale` call under
 * `src/` (the enumeration names the file).
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { get } from 'svelte/store';
import { addMessages, init } from 'svelte-i18n';

import en from '../../locales/en.json';

const { checkTx, pendingSign, submitTx, SECRET } = vi.hoisted(() => ({
    checkTx: vi.fn(),
    pendingSign: vi.fn(async () => ({ ok: true, completed: false })),
    submitTx: vi.fn(async () => ({ queued: true, hash: null })),
    SECRET: new Uint8Array(32).fill(7),
}));

vi.mock('../api', async () => {
    const actual = await vi.importActual<typeof import('../api')>('../api');
    return {
        ...actual,
        checkTx: (...a: unknown[]) => checkTx(...a),
        pendingSign: (...a: unknown[]) => pendingSign(...(a as [])),
        submitTx: (...a: unknown[]) => submitTx(...(a as [])),
    };
});

vi.mock('../node', async () => {
    const actual = await vi.importActual<typeof import('../node')>('../node');
    return { ...actual, refreshSoon: () => {} };
});

vi.mock('../actors', async () => {
    const { writable } = await import('svelte/store');
    const own = (p: any) => typeof p === 'object' && p && 'Member' in p && p.Member === 1;
    return {
        currentActorId: writable<number | null>(1),
        holdsSecret: (id: number) => id === 1,
        heldSecret: (id: number) => (id === 1 ? SECRET : null),
        heldSecretOfParty: (p: any) => (own(p) ? SECRET : null),
        holdsParty: (p: any) => own(p),
        secretOfParty: () => SECRET,
        setNickname: () => {},
    };
});

import { asKey, asMember, tx, type PendingEntryView, type Tx, type TxPlan } from '../api';
import { derivePublicKey } from '../crypto';
import { networkId, networkView } from '../node';
import { composeOffer, send, signPending, signPendingAsKey } from '../submit';
import { toHex, txDigestLocal } from '../txdigest';
import { errorStore } from '../../common/errorStore';

addMessages('en', en as never);
init({ fallbackLocale: 'en', initialLocale: 'en' });

const CHAIN = 'edet-dev';
const NONCE = Array.from({ length: 16 }, (_, i) => i + 1);
const NOT_AFTER = 20_500;
const KEY = derivePublicKey(SECRET);
const REFUSED = 'have not named this seller';

beforeEach(() => {
    checkTx.mockReset();
    checkTx.mockResolvedValue({ ok: false, code: 'ET-MEM-003' });
    pendingSign.mockClear();
    submitTx.mockClear();
    errorStore.clearErrors();
    networkId.set('local');
    networkView.set({ chain_id: CHAIN, epoch: 20_470 } as never);
});

const said = () => get(errorStore).map((e) => e.message).join('\n');
const purchase = (extra: { sellerConfirmed?: boolean } = {}): TxPlan => {
    const { tx: sale, signers } = tx.sale({ seller: asMember(2), buyer: asMember(1), amount: 5, maturityEpochs: 3, sellerConfirmed: true });
    return { tx: sale, signers, ...extra };
};
const entryOf = (t: Tx): PendingEntryView =>
    ({
        digest: toHex(txDigestLocal(CHAIN, t, NONCE, NOT_AFTER)),
        tx: t as unknown as Record<string, unknown>,
        nonce: NONCE,
        not_after_epoch: NOT_AFTER,
        required: [asMember(1)],
        min_sigs: 1,
        signed_by: [],
        opened_epoch: 20_470,
    }) as unknown as PendingEntryView;
const sale = (seller: unknown, buyer: unknown): Tx =>
    ({ Sale: { seller, buyer, amount: 12.5, maturity_epochs: 30, arb: null } }) as unknown as Tx;

describe('send of a purchase', () => {
    it('is refused when the plan never said whether the validators named the seller', async () => {
        expect(await send(purchase())).toBe(false);
        expect(checkTx).not.toHaveBeenCalled();
        expect(pendingSign).not.toHaveBeenCalled();
        expect(said()).toContain(REFUSED);
    });

    it('is refused when they did not', async () => {
        expect(await send(purchase({ sellerConfirmed: false }))).toBe(false);
        expect(pendingSign).not.toHaveBeenCalled();
    });

    it('is signed when they did', async () => {
        expect(await send(purchase({ sellerConfirmed: true }))).toBe(true);
        expect(pendingSign).toHaveBeenCalledOnce();
    });

    it('is not asked of a plan that is not a purchase', async () => {
        checkTx.mockResolvedValue({ ok: true });
        expect(await send(tx.declareSeed(1, 0))).toBe(true);
        expect(submitTx).toHaveBeenCalledOnce();
        expect(said()).not.toContain(REFUSED);
    });
});

describe('every builder of a purchase', () => {
    it('carries the answer, read as no where the caller never asked', () => {
        const plan = tx.sale({ seller: asMember(2), buyer: asMember(1), amount: 5, maturityEpochs: 3 } as never);
        expect(plan.sellerConfirmed).toBe(false);
        const yes = tx.sale({ seller: asMember(2), buyer: asMember(1), amount: 5, maturityEpochs: 3, sellerConfirmed: true });
        expect(yes.sellerConfirmed).toBe(true);
    });

    it('is refused by the signature when it was built without the answer', async () => {
        const plan = tx.sale({ seller: asMember(2), buyer: asMember(1), amount: 5, maturityEpochs: 3 } as never);
        expect(await send(plan)).toBe(false);
        expect(pendingSign).not.toHaveBeenCalled();
    });

    /** The plan, or the code, a form builds is what is signed: each call names the answer. */
    it('names the answer at every call in the app', () => {
        const root = join(__dirname, '..', '..');
        const files: string[] = [];
        const walk = (dir: string) => {
            for (const name of readdirSync(dir)) {
                const path = join(dir, name);
                if (statSync(path).isDirectory()) {
                    if (name !== '__tests__') walk(path);
                } else if (/\.(ts|svelte)$/.test(name)) files.push(path);
            }
        };
        walk(root);
        const bare: string[] = [];
        let calls = 0;
        for (const file of files) {
            const text = readFileSync(file, 'utf8');
            for (const m of text.matchAll(/\b(?:tx\.sale|composeOffer)\(/g)) {
                if (file.endsWith(join('lib', 'submit.ts')) && /function\s+$/.test(text.slice(0, m.index))) continue;
                // The call's own text: to its closing parenthesis.
                let depth = 0;
                let end = m.index! + m[0].length - 1;
                for (; end < text.length; end++) {
                    if (text[end] === '(') depth++;
                    else if (text[end] === ')' && --depth === 0) break;
                }
                calls++;
                if (!text.slice(m.index, end).includes('sellerConfirmed')) bare.push(file.slice(root.length));
            }
        }
        expect(calls).toBeGreaterThanOrEqual(3);
        expect(bare).toEqual([]);
    });
});

describe('a keyed buyer\'s code', () => {
    const fields = (over: object) =>
        ({ seller: asMember(2), amount: 5, maturityEpochs: 3, arb: null, ...over }) as Parameters<typeof composeOffer>[0];

    it('is not signed for a seller nobody was asked about', async () => {
        expect(await composeOffer(fields({}), SECRET)).toBeNull();
        expect(said()).toContain(REFUSED);
    });

    it('is not signed for a seller the validators did not name', async () => {
        expect(await composeOffer(fields({ sellerConfirmed: false }), SECRET)).toBeNull();
    });

    it('is signed for one they did', async () => {
        expect(await composeOffer(fields({ sellerConfirmed: true }), SECRET)).not.toBeNull();
    });
});

describe('a request the signer is asked to co-sign', () => {
    const SELLER = asMember(2);
    const ME = asMember(1);
    const paying = () => entryOf(sale(SELLER, ME));

    it('has them pay a member: not signed until the validators named that member', async () => {
        expect(await signPending(paying())).toBe(false);
        expect(await signPending(paying(), false)).toBe(false);
        expect(pendingSign).not.toHaveBeenCalled();
        expect(said()).toContain(REFUSED);
    });

    it('has them pay a member the validators named: signed', async () => {
        expect(await signPending(paying(), true)).toBe(true);
        expect(pendingSign).toHaveBeenCalledOnce();
    });

    it('has them SELL: signed with nothing asked, as the acceptance rule signs', async () => {
        expect(await signPending(entryOf(sale(ME, SELLER)))).toBe(true);
        expect(pendingSign).toHaveBeenCalledOnce();
    });

    it('has them pay a seller named by key: a key is its own name', async () => {
        expect(await signPending(entryOf(sale(asKey(Array(32).fill(9)), ME)))).toBe(true);
    });

    it('is a request that is not a purchase: nothing asked', async () => {
        expect(await signPending(entryOf({ Exit: { member: 1 } } as unknown as Tx))).toBe(true);
    });

    it('as a key: a purchase from a member is not signed until the validators named them', async () => {
        const mine = asKey(Array.from(KEY));
        const entry = entryOf(sale(SELLER, mine));
        expect(await signPendingAsKey(entry, SECRET)).toBe(false);
        expect(await signPendingAsKey(entry, SECRET, false)).toBe(false);
        expect(pendingSign).not.toHaveBeenCalled();
        expect(await signPendingAsKey(entry, SECRET, true)).toBe(true);
        expect(pendingSign).toHaveBeenCalledOnce();
    });
});
