/**
 * Paying another community and being paid by one, as decisions.
 *
 * A corridor is a member row, so a payment across it is a purchase from or by
 * that row, and the wallet reads it as one: the buyer's form decides where a
 * scanned code is paid (`foreignPay`), and the beneficiary's request is held to
 * the row of its number on the partner's page before it is read as a sale
 * (`readMirror`). Each case
 * here is one where a signature would be wrong or a promise would be false.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';

import en from '../../locales/en.json';

vi.mock('../actors', async () => {
    const { writable } = await import('svelte/store');
    return {
        currentActorId: writable<number | null>(1),
        keyring: writable({}),
        actingSecret: () => null,
        holdsSecret: () => true,
        heldSecret: () => new Uint8Array(32).fill(7),
        heldSecretOfParty: () => new Uint8Array(32).fill(7),
        holdsParty: () => true,
        secretOfParty: () => new Uint8Array(32).fill(7),
    };
});

import { proposalKinds, tx as txBuilders, type CorridorView, type MemberSummary, type RouteView } from '../api';
import { setFingerprint } from '../attest';
import {
    closeLosesText,
    CORRIDOR_WINDOW,
    corridorStatusOf,
    entryTrade,
    evidenceSend,
    foreignPay,
    forwardsKindText,
    groupedFingerprint,
    MAX_RATE_PPB,
    mirrorPaid,
    mirrorSale,
    pageCovers,
    parseSendsPagePath,
    payThere,
    payThereText,
    payThrough,
    planRoute,
    priced,
    proposalForwardingText,
    proposalSetFingerprint,
    proposalUnitText,
    RATE_ONE_PPB,
    rateDecimals,
    rateFromUnits,
    rateKindText,
    rateOf,
    rateStepHolds,
    rateStepRange,
    rateUnits,
    readMirror,
    readPartner,
    readUnit,
    routeStands,
    vouchedPartner,
    routeText,
    sendDestination,
    sendHeadText,
    sendLabel,
    sendStatusText,
    unfunded,
    type Mine,
} from '../corridor';
import { corridorFigures } from '../confirm';
import { addressOfKey, buildPayQrPayload, MAX_PAY_HUBS, mintInvite, parsePayInput, payHubs } from '../invite';
import { customChainId, networkId, networkView } from '../node';
import { memberName } from '../display';
import { membersList } from '../node';
import { pendingCoverage } from '../submit';
import { toHex, txDigestLocal } from '../txdigest';
import { txSummary } from '../txSummary';
import { get } from 'svelte/store';
import {
    KEY_HEX,
    NOT_AFTER,
    NONCE,
    OURS,
    PAID_MINOR,
    PARTNER,
    RATE,
    corridorRow,
    evidenceOf,
    mirrorEntry,
    mirrorTx,
    pageOf,
    pagePath,
    partnerAnswerOf,
    sendRow,
} from './helpers/corridor';
import { bytesToHex, derivePublicKey } from '../crypto';

addMessages('en', en as never);
init({ fallbackLocale: 'en', initialLocale: 'en' });

const ME: Mine = { member: 1, keys: [KEY_HEX] };

describe('the partner’s send, read out of its page', () => {
    it('reads the row of its number off the page the partner’s validators attested', () => {
        expect(evidenceSend(evidenceOf(pageOf(3, [sendRow()])), 3)).toEqual({
            partner: OURS,
            chain_id: PARTNER,
            n: 3,
            sender: 12,
            beneficiary: KEY_HEX,
            amount_minor: 4250,
            day: 100,
            status: 'sent',
            route: [],
            forwarded_from: null,
        });
    });

    it('reads the route past this ledger and the forward it came from, as the row carries them', () => {
        const routed = evidenceOf(pageOf(3, [sendRow({ route: ['edet-far'] })]));
        expect(evidenceSend(routed, 3)).toMatchObject({ route: ['edet-far'], forwarded_from: null });
        const forwarded = evidenceOf(pageOf(3, [sendRow({ forwarded_from: { partner: 'edet-origin', n: 41 } })]));
        expect(evidenceSend(forwarded, 3)).toMatchObject({ route: [], forwarded_from: { partner: 'edet-origin', n: 41 } });
        // Out of the shape the ledger decodes, the page is no page.
        expect(evidenceSend(evidenceOf(pageOf(3, [sendRow({ route: 'edet-far' })])), 3)).toBeNull();
        expect(evidenceSend(evidenceOf(pageOf(3, [sendRow({ route: [7] })])), 3)).toBeNull();
        expect(evidenceSend(evidenceOf(pageOf(3, [sendRow({ forwarded_from: { partner: 'x' } })])), 3)).toBeNull();
    });

    it('picks its own row out of a page of several, whatever comes before it', () => {
        // The page the node shares across the numbers on it: number 2 first, another sender and amount.
        const shared = evidenceOf(pageOf(2, [sendRow({ n: 2, sender: 77, amount_minor: 9_999 }), sendRow(), sendRow({ n: 4, amount_minor: 1 })]));
        expect(evidenceSend(shared, 3)).toMatchObject({ n: 3, sender: 12, amount_minor: 4250 });
        expect(evidenceSend(shared, 2)).toMatchObject({ n: 2, sender: 77, amount_minor: 9_999 });
        // A page with no row of the number says nothing of it.
        expect(evidenceSend(shared, 5)).toBeNull();
        expect(evidenceSend(evidenceOf(pageOf(4, [sendRow({ n: 4 })])), 3)).toBeNull();
        expect(evidenceSend(evidenceOf(pageOf(3, [])), 3)).toBeNull();
    });

    it('reads a page that carries a pruned number beside the row it is about', () => {
        // A number whose record the partner pruned is served lost, its other fields zero or empty.
        const pruned = { n: 2, sender: 0, beneficiary: '', amount_minor: 0, day: 0, status: 'lost' };
        const page = evidenceOf(pageOf(2, [pruned, sendRow()]));
        expect(evidenceSend(page, 3)).toMatchObject({ n: 3, amount_minor: 4250 });
        // That row is no send to read.
        expect(evidenceSend(page, 2)).toBeNull();
    });

    it('reads nothing from bytes that are not a page', () => {
        expect(evidenceSend(evidenceOf('not json'), 3)).toBeNull();
        // One send's body, which a page is not.
        expect(evidenceSend(evidenceOf({ partner: OURS, chain_id: PARTNER, ...sendRow() }), 3)).toBeNull();
        expect(evidenceSend(evidenceOf(pageOf(3, [sendRow({ amount_minor: 0 })])), 3)).toBeNull();
        expect(evidenceSend(evidenceOf(pageOf(3, [sendRow({ amount_minor: 1.5 })])), 3)).toBeNull();
        expect(evidenceSend(evidenceOf(pageOf(3, [sendRow({ beneficiary: 'zz' })])), 3)).toBeNull();
        // A row out of shape spoils the page, as the ledger decodes it whole.
        expect(evidenceSend(evidenceOf(pageOf(2, [sendRow({ n: -1 }), sendRow()])), 3)).toBeNull();
        expect(evidenceSend(evidenceOf(pageOf(2, [sendRow({ n: 2, status: 7 }), sendRow()])), 3)).toBeNull();
        expect(evidenceSend(evidenceOf(pageOf(3, [sendRow()], { from: -1 })), 3)).toBeNull();
        expect(evidenceSend(evidenceOf(pageOf(3, [sendRow()], { next_send: '4' })), 3)).toBeNull();
        expect(evidenceSend(evidenceOf(pageOf(3, [sendRow()], { chain_id: 9 })), 3)).toBeNull();
        expect(evidenceSend(evidenceOf(pageOf(3, [sendRow()], { sends: {} })), 3)).toBeNull();
        expect(evidenceSend(evidenceOf(pageOf(3, [sendRow()])), -1)).toBeNull();
        expect(evidenceSend(null, 3)).toBeNull();
    });
});

describe('the page a mirror’s evidence is', () => {
    it('is read back only in the form the ledger writes', () => {
        expect(parseSendsPagePath(`/corridor/${OURS}/sends?from=3&limit=1`)).toEqual({ reader: OURS, from: 3, limit: 1 });
        expect(parseSendsPagePath('/corridor/a.b_c~d-e/sends?from=0&limit=1024')).toEqual({ reader: 'a.b_c~d-e', from: 0, limit: 1024 });
        for (const path of [
            `/corridor/${OURS}/sends?from=03&limit=1`,
            `/corridor/${OURS}/sends?from=3&limit=01`,
            `/corridor/${OURS}/sends?from=+3&limit=1`,
            `/corridor/${OURS}/sends?limit=1&from=3`,
            `/corridor/${OURS}/sends?from=3&limit=1&x=1`,
            `/corridor/${OURS}/sends?from=3&limit=1/`,
            `/corridor/${OURS}/sends?from=3&limit=1\n`,
            `/corridor/${OURS}/sends?from=3`,
            `/corridor/${OURS}/sends?from=&limit=1`,
            `/corridor//sends?from=3&limit=1`,
            `/corridor/a/b/sends?from=3&limit=1`,
            `/corridor/a b/sends?from=3&limit=1`,
            `corridor/${OURS}/sends?from=3&limit=1`,
            `/corridor/${OURS}/send/3`,
            `/corridor/${OURS}/sends/12`,
            // Past what a double holds whole.
            `/corridor/${OURS}/sends?from=9007199254740993&limit=1`,
        ]) {
            expect(parseSendsPagePath(path), path).toBeNull();
        }
        expect(parseSendsPagePath(null)).toBeNull();
    });

    it('covers a number from its first to its last, within the window, on this chain’s line', () => {
        expect(pageCovers(pagePath(3, 1), OURS, 3)).toBe(true);
        expect(pageCovers(pagePath(0, 8), OURS, 7)).toBe(true);
        expect(pageCovers(pagePath(0, 8), OURS, 8)).toBe(false);
        expect(pageCovers(pagePath(4, 8), OURS, 3)).toBe(false);
        expect(pageCovers(pagePath(0, CORRIDOR_WINDOW), OURS, CORRIDOR_WINDOW - 1)).toBe(true);
        expect(pageCovers(pagePath(0, CORRIDOR_WINDOW + 1), OURS, 3)).toBe(false);
        expect(pageCovers(pagePath(3, 0), OURS, 3)).toBe(false);
        // Another chain's line, unless the chain this device signs for is not known.
        expect(pageCovers(pagePath(3, 1, 'another'), OURS, 3)).toBe(false);
        expect(pageCovers(pagePath(3, 1, 'another'), null, 3)).toBe(true);
        expect(pageCovers(`/corridor/${OURS}/send/3`, null, 3)).toBe(false);
    });
});

describe('a mirror is the sale it is', () => {
    it('holds the transaction to its own evidence and reads it at what it pays here', () => {
        const read = readMirror(mirrorEntry(), ME, OURS);
        expect(read.ok).toBe(true);
        if (!read.ok) return;
        expect(read.mirror).toMatchObject({ partner: PARTNER, n: 3, sender: 12, partnerMinor: 4250, maturityEpochs: 30, row: 5 });
        // The corridor row is the BUYER, the beneficiary the seller who
        // consents, to what the partner's 42.50 pays here at 0.98: 41.65.
        expect(mirrorSale(read.mirror, PAID_MINOR)).toEqual({
            Sale: { seller: { Member: 1 }, buyer: { Member: 5 }, amount: 41.65, maturity_epochs: 30, arb: null },
        });
        expect(entryTrade(mirrorEntry(), ME, OURS, [corridorRow()])).toEqual({ tx: mirrorSale(read.mirror, PAID_MINOR), via: PARTNER });
        // Nothing judges it at a rate this device has not read.
        expect(entryTrade(mirrorEntry(), ME, OURS, null)).toBeNull();
        expect(entryTrade(mirrorEntry(), ME, OURS, [corridorRow({ partner: 'another' })])).toBeNull();
    });

    it('is read the same for a key with no account yet, named by its key', () => {
        const tx = mirrorTx({ seller: { Key: KEY_HEX.match(/../g)!.map((h) => parseInt(h, 16)) } });
        expect(readMirror(mirrorEntry(tx), { member: null, keys: [KEY_HEX] }, OURS).ok).toBe(true);
    });

    const problem = (entry: ReturnType<typeof mirrorEntry>, mine: Mine = ME, chain: string | null = OURS) => {
        const read = readMirror(entry, mine, chain);
        return read.ok ? 'ok' : read.problem;
    };

    it('refuses a mirror that names somebody else than the person it pays', () => {
        // The beneficiary is another key: not this device's.
        expect(problem(mirrorEntry(mirrorTx({ evidence: evidenceOf(pageOf(3, [sendRow({ beneficiary: 'c1'.repeat(32) })])) })))).toBe(
            'beneficiary',
        );
        // The transaction names another member as the seller than this one.
        expect(problem(mirrorEntry(mirrorTx({ seller: { Member: 2 } })))).toBe('seller');
        expect(problem(mirrorEntry(), { member: null, keys: [KEY_HEX] })).toBe('seller');
        // A key seller whose bytes are not the beneficiary's.
        expect(problem(mirrorEntry(mirrorTx({ seller: { Key: Array(32).fill(1) } })))).toBe('seller');
    });

    it('reads its own row off a page the node shares across several numbers', () => {
        // Number 2 first, another sender and another amount; the mirror's number 3 second.
        const shared = evidenceOf(pageOf(2, [sendRow({ n: 2, sender: 77, amount_minor: 9_999 }), sendRow(), sendRow({ n: 4 })]));
        expect(readMirror(mirrorEntry(mirrorTx({ evidence: shared })), ME, OURS)).toMatchObject({
            ok: true,
            mirror: { n: 3, sender: 12, partnerMinor: 4250 },
        });
    });

    it('refuses evidence that is about another send or another corridor', () => {
        // A page with no row of its number: nothing of this send is read.
        expect(problem(mirrorEntry(mirrorTx({ evidence: evidenceOf(pageOf(4, [sendRow({ n: 4 })])) })))).toBe('shape');
        expect(problem(mirrorEntry(mirrorTx({ evidence: evidenceOf(pageOf(3, [sendRow()], { chain_id: 'elsewhere' })) })))).toBe('partner');
        expect(problem(mirrorEntry(mirrorTx({ evidence: evidenceOf(pageOf(3, [sendRow()], { partner: 'another-ours' })) })))).toBe('partner');
        expect(problem(mirrorEntry(mirrorTx({ evidence: evidenceOf(pageOf(3, [sendRow({ status: 'mirrored' })])) })))).toBe('status');
        expect(problem(mirrorEntry(mirrorTx({ evidence: evidenceOf('garbage') })))).toBe('shape');
    });

    it('refuses a path that is not a page of this chain’s line covering its number', () => {
        const at = (path: string) => mirrorEntry(mirrorTx({ evidence: evidenceOf(pageOf(3, [sendRow()]), { path }) }));
        expect(problem(at(pagePath(3, 1)))).toBe('ok');
        expect(problem(at(pagePath(0, 8)))).toBe('ok');
        // Asked from past the number, or ending before it.
        expect(problem(at(pagePath(4, 8)))).toBe('path');
        expect(problem(at(pagePath(0, 3)))).toBe('path');
        // Wider than the window, or asking for nothing.
        expect(problem(at(pagePath(0, CORRIDOR_WINDOW + 1)))).toBe('path');
        expect(problem(at(pagePath(3, 0)))).toBe('path');
        // One send's path, which a page is not.
        expect(problem(at(`/corridor/${OURS}/send/3`))).toBe('path');
        // A page of another reader's line.
        expect(problem(at(pagePath(3, 1, 'another')))).toBe('path');
        // Not the form the ledger writes.
        expect(problem(at(`/corridor/${OURS}/sends?from=03&limit=1`))).toBe('path');
        expect(problem(at(`/corridor/${OURS}/sends?limit=1&from=3`))).toBe('path');
        // Without the chain this device signs for, the form and the cover alone.
        expect(problem(at(pagePath(3, 1, 'another')), ME, null)).toBe('ok');
        expect(problem(at(pagePath(4, 8)), ME, null)).toBe('path');
        expect(problem(at(`/corridor/${OURS}/send/3`), ME, null)).toBe('path');
    });

    it('refuses an entry that names another corridor than its transaction does', () => {
        expect(problem(mirrorEntry(mirrorTx(), { corridor: { partner: 'other', n: 3 } }))).toBe('entry');
        expect(problem(mirrorEntry(mirrorTx(), { corridor: { partner: PARTNER, n: 9 } }))).toBe('entry');
    });

    it('is not a mirror, and says so, for any other transaction', () => {
        const sale = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 1, maturity_epochs: 0, arb: null } };
        expect(entryTrade(mirrorEntry(sale as never), ME, OURS, null)).toEqual({ tx: sale, via: null });
        expect(problem(mirrorEntry(sale as never))).toBe('shape');
        // A mirror that does not hold is judged by nobody.
        expect(entryTrade(mirrorEntry(mirrorTx({ seller: { Member: 2 } })), ME, OURS, [corridorRow()])).toBeNull();
    });
});

describe('a mirror, summarised', () => {
    const deps = {
        t: (_k: string, o?: { default?: string }) => o?.default ?? _k,
        nameOf: (id: number | null | undefined) => `M${id}`,
        fmt: (n: number) => n.toFixed(2),
        dateOf: (epoch: number) => `D${epoch}`,
        epoch: 100,
        coverHorizon: 365,
    };

    it('names what it pays here, the payment it is for, the sender and the community it comes from', () => {
        const s = txSummary(mirrorTx(), { ...deps, me: 1, mirrorPaidMinor: PAID_MINOR });
        expect(s).toContain("You are paid 41.65 for a payment of 42.50 edet-partner units by member 12 of edet-partner, at this community's rate");
        expect(s).toContain('due D130');
        // Said of somebody else’s request in the third person.
        expect(txSummary(mirrorTx(), { ...deps, me: 2, mirrorPaidMinor: PAID_MINOR })).toContain(
            'M1 is paid 41.65 for a payment of 42.50 edet-partner units by member 12 of edet-partner',
        );
        // Unchecked, it names the partner's payment alone and says the rate is not read.
        const unpriced = txSummary(mirrorTx(), { ...deps, me: 1, mirrorPaidMinor: null });
        expect(unpriced).toContain('A payment of 42.50 edet-partner units by member 12 of edet-partner through the corridor');
        expect(unpriced).toContain('which this device has not read');
        expect(unpriced).not.toContain('You are paid');
    });

    it('names the sender and the amount of its own row on a shared page', () => {
        const shared = evidenceOf(pageOf(2, [sendRow({ n: 2, sender: 77, amount_minor: 9_999 }), sendRow()]));
        const s = txSummary(mirrorTx({ evidence: shared }), { ...deps, me: 1, mirrorPaidMinor: PAID_MINOR });
        expect(s).toContain("You are paid 41.65 for a payment of 42.50 edet-partner units by member 12 of edet-partner, at this community's rate");
        expect(s).not.toContain('99.99');
        expect(s).not.toContain('77@');
        // A page without its row is evidence this device cannot read.
        expect(txSummary(mirrorTx({ evidence: evidenceOf(pageOf(4, [sendRow({ n: 4 })])) }), deps)).toContain(
            'whose evidence this device cannot read',
        );
    });

    it('says when it cannot read the evidence, and flags a term past the cover horizon', () => {
        expect(txSummary(mirrorTx({ evidence: evidenceOf('garbage') }), deps)).toContain('whose evidence this device cannot read');
        expect(txSummary(mirrorTx({ maturity_epochs: 400 }), { ...deps, me: 1, mirrorPaidMinor: PAID_MINOR })).toContain(
            'the community covers none of it',
        );
    });
});

/**
 * **The served digest covers the entry’s own fields, evidence included.** The
 * node names the digest beside the transaction it shows, and a mirror carries
 * the partner’s bytes: one changed byte of them is a different transaction.
 */
describe('a mirror entry’s digest', () => {
    beforeEach(() => {
        networkId.set('local');
        customChainId.set('');
        networkView.set({ chain_id: OURS, epoch: 100 } as never);
    });

    it('covers the transaction it shows, the evidence bytes among them', () => {
        expect(pendingCoverage(mirrorEntry())).toBe('covers');
        expect(toHex(txDigestLocal(OURS, mirrorTx() as never, NONCE, NOT_AFTER))).toBe(mirrorEntry().digest);
    });

    it('contradicts an entry whose evidence is not the one the digest was taken over', () => {
        const honest = mirrorEntry();
        // The amount in the body is the one thing the beneficiary consents to.
        const forged = mirrorEntry(mirrorTx({ evidence: evidenceOf(pageOf(3, [sendRow({ amount_minor: 425_000 })])) }), {
            digest: honest.digest,
        });
        expect(pendingCoverage(forged)).toBe('contradicted');
        const reattested = mirrorEntry(mirrorTx({ evidence: evidenceOf(pageOf(3, [sendRow()]), { attestations: [] }) }), {
            digest: honest.digest,
        });
        expect(pendingCoverage(reattested)).toBe('contradicted');
    });

    it('covers the rate the mirror signs, so a rate the digest was not taken over is contradicted', () => {
        const honest = mirrorEntry();
        // The node shows the mirror at another rate beside the digest it took.
        const moved = mirrorEntry(mirrorTx({ rate_ppb: RATE + 1 }), { digest: honest.digest });
        expect(pendingCoverage(moved)).toBe('contradicted');
        // A mirror with no rate is no transaction this device can encode.
        const { rate_ppb: _dropped, ...unrated } = mirrorTx().CorridorMirror;
        expect(pendingCoverage({ ...honest, tx: { CorridorMirror: unrated } })).toBe('contradicted');
    });
});

describe('where a scanned code is paid', () => {
    const secret = new Uint8Array(32).fill(9);
    const open = (partner: string, status: CorridorView['status'] = 'open'): CorridorView => corridorRow({ partner, status });
    const pay = (chain: string) => {
        const inv = mintInvite(secret, chain, 1_900_000_000);
        const address = addressOfKey(chain, inv.keyHex);
        return { inv, address, parsed: parsePayInput(buildPayQrPayload(chain, address, inv))! };
    };

    it('is an ordinary purchase when the code is of this chain, or of none', () => {
        expect(foreignPay(pay(OURS).parsed, OURS, [open(PARTNER)], true)).toEqual({ kind: 'home' });
        expect(foreignPay({ ...pay(OURS).parsed, chainId: null }, OURS, [], true)).toEqual({ kind: 'home' });
        // A device with no declared chain compares nothing.
        expect(foreignPay(pay(PARTNER).parsed, null, [open(PARTNER)], true)).toEqual({ kind: 'home' });
    });

    it('goes through the corridor when the home node lists one open to the code’s chain', () => {
        const p = pay(PARTNER);
        expect(foreignPay(p.parsed, OURS, [open('other'), open(PARTNER)], true)).toEqual({
            kind: 'corridor',
            partner: PARTNER,
            row: 5,
            keyHex: p.inv.keyHex,
            route: [],
            to: PARTNER,
            // The partner's rate for its corridor to us, as the node last saw it: not yet.
            rates: [null],
        });
    });

    it('asks the node for a way where no corridor is open, and says there is none once it answered none', () => {
        expect(foreignPay(pay(PARTNER).parsed, OURS, [], true)).toEqual({ kind: 'searching', chain: PARTNER, ask: PARTNER });
        const none = new Map([[PARTNER, { to: PARTNER, direct: false, via: [] }]]);
        expect(foreignPay(pay(PARTNER).parsed, OURS, [], true, none)).toEqual({ kind: 'no-route', chain: PARTNER });
        expect(foreignPay(pay(PARTNER).parsed, OURS, [open('other')], true, none)).toEqual({ kind: 'no-route', chain: PARTNER });
        // A closed corridor carries nothing; a view that failed is no way either.
        const failed = new Map([[PARTNER, null]]);
        expect(foreignPay(pay(PARTNER).parsed, OURS, [open(PARTNER, 'closed')], true, failed)).toEqual({ kind: 'no-route', chain: PARTNER });
    });

    it('says nothing while the corridors have not been read', () => {
        expect(foreignPay(pay(PARTNER).parsed, OURS, null, true)).toEqual({ kind: 'unknown' });
    });

    it('does not pay a key it cannot tie to the address it was shown', () => {
        const p = pay(PARTNER);
        const other = mintInvite(new Uint8Array(32).fill(3), PARTNER, 1_900_000_000);
        const swapped = parsePayInput(buildPayQrPayload(PARTNER, p.address, other))!;
        expect(foreignPay(swapped, OURS, [open(PARTNER)], true)).toEqual({ kind: 'no-key', chain: PARTNER });
        // Nor a code that carries no key at all (a damaged invitation).
        expect(foreignPay({ ...p.parsed, invite: null }, OURS, [open(PARTNER)], true)).toEqual({ kind: 'no-key', chain: PARTNER });
    });

    it('needs an account here to send from', () => {
        expect(foreignPay(pay(PARTNER).parsed, OURS, [open(PARTNER)], false)).toEqual({ kind: 'no-account', chain: PARTNER });
    });
});

describe('a send is funded only', () => {
    it('is refused when the payment line leaves an IOU above dust, and not when it leaves none', () => {
        expect(unfunded({ iou: 5 })).toBe(true);
        // Any remainder above zero, dust included: the ledger refuses a cent too.
        expect(unfunded({ iou: 0.01 })).toBe(true);
        expect(unfunded({ iou: 0.001 })).toBe(true);
        expect(unfunded({ iou: 0 })).toBe(false);
        // Not known is not a verdict: the dry run decides.
        expect(unfunded({ iou: null })).toBe(false);
        expect(unfunded(null)).toBe(false);
    });

    it('says the refusal in the words the ledger’s code carries', () => {
        expect((en as { errors: Record<string, string> }).errors['ET-COR-002']).toBe(
            'A payment to another community is paid from your negative debt and your cover; nothing is left to pay as an IOU. This one would leave an IOU, so it cannot cross: pay what they carry, or wait until you are paid.',
        );
    });
});

describe('a send, followed by its number', () => {
    const t = (key: string, o?: { values?: Record<string, unknown>; default?: string }) => o?.default ?? key;

    it('is "Waiting on" the partner while in flight, "Paid" once mirrored, "Refunded" once refused', () => {
        expect(sendHeadText({ partner: PARTNER, route: [] }, t)).toBe('Sent to edet-partner');
        expect(sendStatusText('sent', PARTNER, t)).toBe('Waiting on edet-partner');
        expect(sendStatusText('mirrored', PARTNER, t)).toBe('Paid');
        expect(sendStatusText('refunded', PARTNER, t)).toBe('Refunded');
        expect(sendLabel('sent')).toBe('waiting');
        expect(sendLabel('mirrored')).toBe('paid');
        expect(sendLabel('refunded')).toBe('refunded');
    });

    it('says how a lost send was lost, read off the corridor’s status', () => {
        expect(sendLabel('lost')).toBe('lost');
        // In flight when the corridor closed.
        expect(sendStatusText('lost', PARTNER, t, 'closed')).toBe('Lost when the corridor closed');
        // The corridor is open: a retention of calendar days passed with no word from the partner.
        expect(sendStatusText('lost', PARTNER, t, 'open')).toBe('Lost — edet-partner never settled it');
        // Not listed, or not read yet: lost, and no more is claimed.
        expect(sendStatusText('lost', PARTNER, t)).toBe('Lost');
        expect(corridorStatusOf([corridorRow({ status: 'closed' })], PARTNER)).toBe('closed');
        expect(corridorStatusOf([corridorRow()], PARTNER)).toBe('open');
        expect(corridorStatusOf([corridorRow()], 'another')).toBeNull();
        expect(corridorStatusOf(null, PARTNER)).toBeNull();
        const corridor = (en as unknown as { corridor: Record<string, string> }).corridor;
        expect(corridor.statusLost).toBe('Lost when the corridor closed');
        expect(corridor.statusLostUnsettled).toBe('Lost — {chain} never settled it');
        // The rule behind both, said once above the list.
        expect(corridor.sendsLostNote).toContain('lost a year after it was sent');
    });

    it('says on a vote to close how many payments still waiting would be lost, and nothing where none are', () => {
        const kind = { type: 'close_corridor', partner_chain_id: PARTNER, sends_in_flight: 3 };
        expect(closeLosesText(kind, t)).toBe(`3 payments still waiting on ${PARTNER} would be lost.`);
        expect(closeLosesText({ ...kind, sends_in_flight: 0 }, t)).toBeNull();
        expect(closeLosesText({ partner_chain_id: PARTNER }, t)).toBeNull();
        const corridor = (en as unknown as { corridor: Record<string, string> }).corridor;
        expect(corridor.proposalLost).toBe('{n} payments still waiting on {chain} would be lost.');
    });

    it('says the floor on a first payment to a new key once, as a rule', () => {
        const corridor = (en as unknown as { corridor: Record<string, string> }).corridor;
        // The figure is THIS ledger's seat unit; the partner's may differ.
        expect(corridor.payFirst).toBe(
            "A first payment to a key with no account on {chain} must be at least that community's seat unit (here {unit}; theirs may differ).",
        );
        const errors = (en as { errors: Record<string, string> }).errors;
        expect(errors['ET-COR-011']).toBe('A first payment to a new key must be at least the seat unit.');
        // What one member may leave waiting is its STALE payments, two; a hub's row sixty-four.
        expect(errors['ET-COR-012']).toBe(
            "At most two of your payments may wait on a corridor for more than a day without being signed for, and this one holds two; a corridor carrying other communities' payments on holds sixty-four. Wait until one is paid or refunded.",
        );
    });

    it('does not call a refusal not yet settled a refund: the money has not come back', () => {
        expect(sendLabel('refused')).toBe('waiting');
        expect(sendStatusText('refused', PARTNER, t)).toBe('Waiting on edet-partner');
    });

    it('is worded in en.json as it is in the code', () => {
        const corridor = (en as unknown as { corridor: Record<string, string> }).corridor;
        expect(corridor.sentTo).toBe('Sent to {chain}');
        expect(corridor.statusWaiting).toBe('Waiting on {chain}');
        expect(corridor.statusPaid).toBe('Paid');
        expect(corridor.statusRefunded).toBe('Refunded');
    });
});

describe('a corridor row is a community, never a person', () => {
    it('reads "Corridor to <partner>" wherever a member is named', () => {
        const row = { id: 5, address: '0x' + '55'.repeat(20), status: 'active', corridor: PARTNER } as unknown as MemberSummary;
        const person = { id: 6, address: '0x' + '66'.repeat(20), status: 'active', corridor: null } as unknown as MemberSummary;
        membersList.set([row, person]);
        expect(get(memberName)(5)).toBe('Corridor to edet-partner');
        expect(get(memberName)(6)).toBe('0x666666…6666');
    });
});

describe('a partner’s set, as a vote records it', () => {
    const v = (key: string, power: number) => ({ consensus_key: key, power });
    const k1 = 'a1'.repeat(32);
    const k2 = 'b2'.repeat(32);

    it('is read sorted by key, with a fingerprint computed here', () => {
        const read = readPartner({ chain_id: PARTNER, validators: [v(k2, 5), v(k1, 3)] }, 77)!;
        expect(read.chainId).toBe(PARTNER);
        expect(read.height).toBe(77);
        expect(read.set.map(([, power]) => power)).toEqual([3, 5]);
        expect(read.fingerprint).toBe(setFingerprint([{ key: k1, power: 3 }, { key: k2, power: 5 }]));
        expect(groupedFingerprint(read.fingerprint).split(' ')).toHaveLength(8);
    });

    it('is a set a vote can record, or nothing', () => {
        expect(readPartner({ chain_id: PARTNER, validators: [] }, 1)).toBeNull();
        expect(readPartner({ chain_id: PARTNER, validators: [v(k1, 1), v(k1, 2)] }, 1)).toBeNull();
        expect(readPartner({ chain_id: PARTNER, validators: [v('zz', 1)] }, 1)).toBeNull();
        expect(readPartner({ chain_id: PARTNER, validators: [v(k1, 0)] }, 1)).toBeNull();
        expect(readPartner({ chain_id: PARTNER, validators: [v(k1, 1)] }, -1)).toBeNull();
        expect(readPartner({ chain_id: '', validators: [v(k1, 1)] }, 1)).toBeNull();
        // A node that attested nothing gives no height, and nothing is proposed.
        expect(readPartner({ chain_id: PARTNER, validators: [v(k1, 1)] }, null)).toBeNull();
    });

    it('shows a proposal’s set as the same fingerprint, from the rows the node discloses', () => {
        const rows = [v(k1, 3), v(k2, 5)];
        expect(proposalSetFingerprint({ partner_set: rows })).toBe(setFingerprint([{ key: k1, power: 3 }, { key: k2, power: 5 }]));
        expect(proposalSetFingerprint({ partner_set: [] })).toBeNull();
        expect(proposalSetFingerprint({ type: 'close_corridor' })).toBeNull();
    });
});

/**
 * **An opening or a repointing believes what the partner's own set vouches
 * for, at the smallest height it attested.** One node used to be read, its
 * attestation header parsed and never checked: a node serving the real set
 * with a header signed by a key outside it, at a height of 2^53, had the vote
 * record a height no set or unit update could ever pass, and the record lapsed
 * for good. Now every node given is read, an answer counts only where its
 * attestation verifies over the bytes served by a key of the set that body
 * names, the set must be vouched for by more than a third of its own power,
 * and the height is the smallest the counted answers carry.
 *
 * Mutations that bite: count an answer whose attester is outside the set
 * (the outsider's absurd height is recorded), take the largest height rather
 * than the smallest, or skip the signature check (a header naming a set key
 * under another key's signature counts).
 */
describe('a partner read for a vote, from every node given', () => {
    const SET_PATH = '/network/validators';
    const UNIT_PATH = '/corridor/unit';
    const secrets = [1, 2, 3].map((i) => new Uint8Array(32).fill(0x40 + i));
    const keyHex = (s: Uint8Array) => bytesToHex(derivePublicKey(s));
    const body = { chain_id: PARTNER, validators: secrets.map((s) => ({ consensus_key: keyHex(s), power: 1 })) };
    const unitBody = { chain_id: PARTNER, v_base_minor: 1_000_000 };
    const outsider = new Uint8Array(32).fill(0x7f);
    const ABSURD = Number.MAX_SAFE_INTEGER;
    const setOf = (url: string, secret: Uint8Array, height: number, b: unknown = body) =>
        partnerAnswerOf(url, SET_PATH, b, secret, height);
    const unitOf = (url: string, secret: Uint8Array, height: number, b: unknown = unitBody) =>
        partnerAnswerOf(url, UNIT_PATH, b, secret, height);

    it('believes the set at the smallest height its validators attested, and the unit they signed', () => {
        const r = vouchedPartner(
            [setOf('http://a', secrets[0], 101), setOf('http://b', secrets[1], 100)],
            [unitOf('http://a', secrets[0], 102), unitOf('http://b', secrets[1], 103)],
        );
        expect(r.ok && r.read.height).toBe(100);
        expect(r.ok && r.read.fingerprint).toBe(readPartner(body, 1)!.fingerprint);
        expect(r.ok && r.unit).toBe(1_000_000);
        expect(r.ok && r.validators).toBe(2);
    });

    it('refuses a header signed by a key outside the set the body names, at whatever height', () => {
        expect(vouchedPartner([setOf('http://liar', outsider, ABSURD)], [])).toEqual({ ok: false, why: 'unanswered' });
        // Beside honest answers it counts nothing, and the height is theirs.
        const r = vouchedPartner(
            [setOf('http://liar', outsider, ABSURD), setOf('http://a', secrets[0], 90), setOf('http://b', secrets[1], 91)],
            [],
        );
        expect(r.ok && r.read.height).toBe(90);
    });

    it('takes the smallest height, so a validator of the set signing an absurd one records nothing past the others', () => {
        const r = vouchedPartner(
            [setOf('http://a', secrets[0], ABSURD), setOf('http://b', secrets[1], 77), setOf('http://c', secrets[2], 78)],
            [],
        );
        expect(r.ok && r.read.height).toBe(77);
    });

    it('believes nothing one validator of three signed alone: a third is not more than a third', () => {
        expect(vouchedPartner([setOf('http://a', secrets[0], 5)], [])).toEqual({ ok: false, why: 'unvouched' });
        // The same validator behind two nodes counts once.
        expect(vouchedPartner([setOf('http://a', secrets[0], 5), setOf('http://a2', secrets[0], 6)], [])).toEqual({
            ok: false,
            why: 'unvouched',
        });
    });

    it('refuses an attestation that does not sign the bytes served', () => {
        // The same set, served as other bytes than the ones the header signs:
        // the key is in the set, the signature is not over what arrived.
        const signed = setOf('http://a', secrets[0], 100);
        const served = { ...signed, body: new TextEncoder().encode(`${JSON.stringify(body)} `) };
        expect(readPartner(JSON.parse(new TextDecoder().decode(served.body)), 100)).not.toBeNull();
        expect(vouchedPartner([served, setOf('http://c', secrets[2], 100)], [])).toEqual({ ok: false, why: 'unvouched' });
        expect(vouchedPartner([signed, setOf('http://c', secrets[2], 100)], []).ok).toBe(true);
    });

    it('believes neither of two sets that each vouch for themselves', () => {
        const own = { chain_id: PARTNER, validators: [{ consensus_key: keyHex(outsider), power: 1 }] };
        const r = vouchedPartner(
            [setOf('http://a', secrets[0], 10), setOf('http://b', secrets[1], 10), setOf('http://own', outsider, 10, own)],
            [],
        );
        expect(r).toEqual({ ok: false, why: 'split' });
    });

    it('takes no unit the set did not sign, and a unit read lower lowers the height', () => {
        const liarUnit = unitOf('http://liar', outsider, 50, { chain_id: PARTNER, v_base_minor: 7 });
        const r = vouchedPartner(
            [setOf('http://a', secrets[0], 100), setOf('http://b', secrets[1], 100)],
            [liarUnit, unitOf('http://a', secrets[0], 98), unitOf('http://b', secrets[1], 99)],
        );
        expect(r.ok && r.unit).toBe(1_000_000);
        expect(r.ok && r.read.height).toBe(98);
        const none = vouchedPartner([setOf('http://a', secrets[0], 100), setOf('http://b', secrets[1], 100)], [liarUnit]);
        expect(none.ok && none.unit).toBeNull();
    });
});

describe('what a mirror pays here', () => {
    it('is the partner’s amount at this ledger’s rate, floored to a minor unit, exactly as the ledger forms it', () => {
        expect(priced(RATE_ONE_PPB, 4250)).toBe(4250);
        expect(priced(RATE, 4250)).toBe(PAID_MINOR);
        // Floored, never rounded: 0.999999999 of a cent is nothing.
        expect(priced(RATE_ONE_PPB - 1, 1)).toBe(0);
        expect(priced(2 * RATE_ONE_PPB + 1, 10_000)).toBe(20_000);
        // Past what a double holds exactly, the BigInt product is still exact.
        expect(priced(MAX_RATE_PPB, 9_000_000_000_000)).toBe(Number((9_000_000_000_000n * 2n ** 40n) / 1_000_000_000n));
    });

    it('is checked against the figure the node served beside the entry', () => {
        expect(mirrorPaid(mirrorEntry(), [corridorRow()])).toEqual({
            state: 'checked',
            paidMinor: PAID_MINOR,
            partnerMinor: 4250,
            ratePpb: RATE,
        });
        expect(rateOf([corridorRow()], PARTNER)).toBe(RATE);
    });

    it('reads the partner’s amount off its own row of a shared page', () => {
        // Number 2 first, 99.99 of the partner's units; the mirror's number 3 second, 42.50.
        const shared = mirrorEntry(mirrorTx({ evidence: evidenceOf(pageOf(2, [sendRow({ n: 2, amount_minor: 9_999 }), sendRow()])) }));
        expect(mirrorPaid(shared, [corridorRow()])).toEqual({ state: 'checked', paidMinor: PAID_MINOR, partnerMinor: 4250, ratePpb: RATE });
        // A page without its row: nothing to price.
        const missing = mirrorEntry(mirrorTx({ evidence: evidenceOf(pageOf(4, [sendRow({ n: 4 })])) }));
        expect(mirrorPaid(missing, [corridorRow()]).state).toBe('unknown');
    });

    it('contradicts an entry that says it pays other than the rate gives', () => {
        // One cent more than the rate gives: the node says other than the ledger would book.
        const inflated = mirrorEntry(mirrorTx(), { corridor: { partner: PARTNER, n: 3, rate_ppb: RATE, amount_paid_minor: PAID_MINOR + 1 } });
        expect(mirrorPaid(inflated, [corridorRow()])).toEqual({
            state: 'contradicted',
            why: 'amount',
            servedMinor: PAID_MINOR + 1,
            expectedMinor: PAID_MINOR,
        });
        // The partner's amount one to one, at a corridor that pays 0.98.
        const oneToOne = mirrorEntry(mirrorTx(), { corridor: { partner: PARTNER, n: 3, rate_ppb: RATE, amount_paid_minor: 4250 } });
        expect(mirrorPaid(oneToOne, [corridorRow()]).state).toBe('contradicted');
        // And so it is judged as a sale by nobody.
        expect(entryTrade(inflated, ME, OURS, [corridorRow()])).toBeNull();
    });

    it('contradicts a mirror that signs another rate than the one /corridors lists, whatever figure it serves', () => {
        // The seller would sign one to one while the corridor pays 0.98: the
        // ledger refuses that mirror (ET-COR-014), and the figure beside it is
        // the one its own rate gives, so only the rate tells.
        const stale = mirrorEntry(mirrorTx({ rate_ppb: RATE_ONE_PPB }), {
            corridor: { partner: PARTNER, n: 3, rate_ppb: RATE_ONE_PPB, amount_paid_minor: 4250 },
        });
        expect(mirrorPaid(stale, [corridorRow()])).toEqual({
            state: 'contradicted',
            why: 'rate',
            servedMinor: 4250,
            expectedMinor: PAID_MINOR,
        });
        expect(entryTrade(stale, ME, OURS, [corridorRow()])).toBeNull();
        // The same mirror is checked once the listing says the rate it signs.
        expect(mirrorPaid(stale, [corridorRow({ rate_ppb: RATE_ONE_PPB })]).state).toBe('checked');
        // A rate served beside the entry other than the one the mirror signs.
        const beside = mirrorEntry(mirrorTx(), { corridor: { partner: PARTNER, n: 3, rate_ppb: RATE + 1, amount_paid_minor: PAID_MINOR } });
        expect(mirrorPaid(beside, [corridorRow()])).toMatchObject({ state: 'contradicted', why: 'rate' });
        // A mirror that signs no rate at all is no mirror the ledger takes.
        const { rate_ppb: _dropped, ...unrated } = mirrorTx().CorridorMirror;
        expect(mirrorPaid({ ...mirrorEntry(), tx: { CorridorMirror: unrated } }, [corridorRow()])).toMatchObject({
            state: 'contradicted',
            why: 'rate',
        });
    });


    it('is not known without a rate, a body or a served figure, and decides nothing then', () => {
        expect(mirrorPaid(mirrorEntry(), null).state).toBe('unknown');
        expect(mirrorPaid(mirrorEntry(), [corridorRow({ rate_ppb: 0 })]).state).toBe('unknown');
        expect(mirrorPaid(mirrorEntry(mirrorTx(), { corridor: { partner: PARTNER, n: 3 } }), [corridorRow()]).state).toBe('unknown');
        expect(mirrorPaid(mirrorEntry(mirrorTx({ evidence: evidenceOf('garbage') })), [corridorRow()]).state).toBe('unknown');
        const sale = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 1, maturity_epochs: 0, arb: null } };
        expect(mirrorPaid(mirrorEntry(sale as never), [corridorRow()]).state).toBe('unknown');
    });

    it('is confirmed on the figures the wallet acts on, never on the partner’s rate one node saw', () => {
        const one = corridorFigures([corridorRow({ partner_rate_ppb: 970_000_000, partner_forwarding: true })]);
        // Nor the partner's dial as one node saw it beside its rate.
        const other = corridorFigures([corridorRow({ partner_rate_ppb: null, partner_forwarding: null, next_mirror: 9 })]);
        expect(one).not.toBeNull();
        expect(one).toBe(other);
        expect(corridorFigures([corridorRow({ rate_ppb: RATE + 1 })])).not.toBe(one);
        expect(corridorFigures({ error: 'nope' })).toBeNull();
    });
});

describe('the pay form’s line about what arrives there', () => {
    const t = (_key: string, o?: { values?: Record<string, unknown>; default?: string }) => o?.default ?? _key;
    const fmt = (n: number, d?: number) => n.toFixed(d ?? 2);

    it('says about what a payment here pays there, at the partner’s rate as the node last saw it', () => {
        // The partner pays 0.98 of its units for one of ours.
        expect(payThere(100, 980_000_000)).toBe(98);
        expect(payThereText(100, 980_000_000, t, fmt)).toBe('100.00 here pays about 98.00 there, as this node last saw it');
        // Floored to a minor unit, as the partner's ledger books it.
        expect(payThere(0.01, RATE_ONE_PPB - 1)).toBe(0);
    });

    it('says the node has not seen the rate where it has not, and nothing without an amount', () => {
        expect(payThere(100, null)).toBeNull();
        expect(payThereText(100, null, t, fmt)).toContain('has not yet seen the rate');
        expect(payThereText(0, 980_000_000, t, fmt)).toBeNull();
        expect(payThereText(Number.NaN, 980_000_000, t, fmt)).toBeNull();
    });

    it('says once, in en.json as in the code, that the person paid consents to the exact figure', () => {
        const corridor = (en as unknown as { corridor: Record<string, string> }).corridor;
        expect(corridor.payThere).toBe('{here} here pays about {there} there, as this node last saw it');
        expect(corridor.payRateNote).toContain('consents to it when they sign');
    });
});

describe('a rate vote', () => {
    const t = (_key: string, o?: { values?: Record<string, unknown>; default?: string }) => o?.default ?? _key;
    const fmt = (n: number, d?: number) => n.toFixed(d ?? 2);

    it('is typed as units here for one of theirs, and carried in billionths', () => {
        expect(rateFromUnits(0.98)).toBe(RATE);
        expect(rateFromUnits(1)).toBe(RATE_ONE_PPB);
        expect(rateFromUnits(0)).toBeNull();
        expect(rateFromUnits(-1)).toBeNull();
        expect(rateFromUnits(Number.NaN)).toBeNull();
        // Past 2^40 billionths, about 1,100 units here per one of theirs, the range ends.
        expect(rateFromUnits(1_100)).toBeNull();
        expect(rateDecimals(RATE)).toBe(2);
        expect(rateDecimals(1_234_567_891)).toBe(9);
        expect(rateDecimals(2 * RATE_ONE_PPB)).toBe(2);
    });

    it('moves one step, within a factor of two of the rate in force, and is refused outside it', () => {
        expect(rateStepHolds(RATE_ONE_PPB, 2 * RATE_ONE_PPB)).toBe(true);
        expect(rateStepHolds(RATE_ONE_PPB, RATE_ONE_PPB / 2)).toBe(true);
        expect(rateStepHolds(RATE_ONE_PPB, 2 * RATE_ONE_PPB + 1)).toBe(false);
        expect(rateStepHolds(RATE_ONE_PPB, RATE_ONE_PPB / 2 - 1)).toBe(false);
        expect(rateStepHolds(MAX_RATE_PPB, MAX_RATE_PPB + 1)).toBe(false);
        expect(rateStepHolds(1, 0)).toBe(false);
        expect(rateStepRange(RATE_ONE_PPB)).toEqual({ low: 0.5, high: 2 });
    });

    it('is named on the proposals list as the rate it sets', () => {
        const kind = { type: 'corridor_rate', partner_chain_id: PARTNER, rate_ppb: RATE };
        expect(rateKindText(kind, t, fmt)).toBe('Set the rate of the corridor to edet-partner: 1 edet-partner unit = 0.98 units here');
    });

    // The ledger carries a rate past 2^40 as either side's unit moves (a unit
    // followed, a repointing, a re-denomination): read anywhere, so the rule
    // still signs a mirror there; only a proposal is held to the range.
    it('reads a rate the ledger carries past what a vote may propose, and proposes none past it', () => {
        const high = MAX_RATE_PPB * 4;
        expect(rateOf([corridorRow({ rate_ppb: high })], PARTNER)).toBe(high);
        const paid = priced(high, 4250);
        const entry = mirrorEntry(mirrorTx({ rate_ppb: high }), {
            corridor: { partner: PARTNER, n: 3, rate_ppb: high, amount_paid_minor: paid },
        });
        expect(mirrorPaid(entry, [corridorRow({ rate_ppb: high })])).toEqual({
            state: 'checked',
            paidMinor: paid,
            partnerMinor: 4250,
            ratePpb: high,
        });
        expect(payThere(1, high)).toBe(priced(high, 100) / 100);
        expect(rateKindText({ partner_chain_id: PARTNER, rate_ppb: high }, t, fmt)).toBe(
            'Set the rate of the corridor to edet-partner: 1 edet-partner unit = 4398.046511104 units here',
        );
        // A vote proposes inside [1, 2^40] and nothing past it.
        expect(rateFromUnits(rateUnits(high))).toBeNull();
        expect(rateStepHolds(high, high)).toBe(false);
        expect(rateStepHolds(high, MAX_RATE_PPB)).toBe(false);
        // Nothing under one billionth, and nothing a double does not hold whole.
        expect(rateOf([corridorRow({ rate_ppb: 0 })], PARTNER)).toBeNull();
        expect(rateOf([corridorRow({ rate_ppb: 2 ** 53 })], PARTNER)).toBeNull();
    });
});

describe('a partner’s unit, as an opening records it', () => {
    const t = (_key: string, o?: { values?: Record<string, unknown>; default?: string }) => o?.default ?? _key;
    const fmt = (n: number, d?: number) => n.toFixed(d ?? 2);

    it('is read off the partner’s own answer, of the chain whose set was read', () => {
        expect(readUnit({ chain_id: PARTNER, v_base_minor: 100_000 }, PARTNER)).toBe(100_000);
        expect(readUnit({ chain_id: 'another', v_base_minor: 100_000 }, PARTNER)).toBeNull();
        expect(readUnit({ chain_id: PARTNER, v_base_minor: 0 }, PARTNER)).toBeNull();
        expect(readUnit({ chain_id: PARTNER, v_base_minor: 1.5 }, PARTNER)).toBeNull();
        expect(readUnit(null, PARTNER)).toBeNull();
    });

    it('is shown on the proposal beside the set, for the same check', () => {
        expect(proposalUnitText({ type: 'open_corridor', partner_unit: 100_000 }, t, fmt)).toBe('Records its unit as 1000.00 (its v_base).');
        expect(proposalUnitText({ type: 'close_corridor' }, t, fmt)).toBeNull();
    });
});

// ------------------------------------------------------------ stamp 13 ----

/** A route view as the member's own node answers `/corridor/route?to=`. */
const routeView = (to: string, via: RouteView['via'] = []): RouteView => ({ to, direct: false, via });
const via = (partner: string, over: Partial<RouteView['via'][number]> = {}): RouteView['via'][number] => ({
    partner,
    rate_ppb: RATE_ONE_PPB,
    partner_rate_ppb: null,
    onward_rate_ppb: null,
    ...over,
});
const views = (...vs: RouteView[]) => new Map<string, RouteView | null>(vs.map((v) => [v.to, v]));
const DEST = 'edet-dest';
const HUB = 'edet-hub';
const NEXT = 'edet-next';

describe('a route to another community', () => {
    const open = (partner: string, over: Partial<CorridorView> = {}): CorridorView => corridorRow({ partner, ...over });

    it('goes straight through a corridor open to the chain, with no route past it', () => {
        expect(planRoute(DEST, [], OURS, [open(DEST, { row: 9, partner_rate_ppb: 970_000_000 })], new Map())).toEqual({
            kind: 'route',
            route: { partner: DEST, row: 9, route: [], to: DEST, rates: [970_000_000] },
        });
    });

    it('asks the node first, then goes through a partner that forwards to the chain: route [chain]', () => {
        const corridors = [open(PARTNER, { row: 5 })];
        expect(planRoute(DEST, [], OURS, corridors, new Map())).toEqual({ kind: 'ask', to: DEST });
        const answered = views(routeView(DEST, [via(PARTNER, { partner_rate_ppb: 980_000_000, onward_rate_ppb: 1_500_000_000 })]));
        expect(planRoute(DEST, [], OURS, corridors, answered)).toEqual({
            kind: 'route',
            route: { partner: PARTNER, row: 5, route: [DEST], to: DEST, rates: [980_000_000, 1_500_000_000] },
        });
        // The partner's rate falls back to what `/corridors` lists for it; the onward one stays unseen.
        const bare = views(routeView(DEST, [via(PARTNER)]));
        expect(planRoute(DEST, [], OURS, [open(PARTNER, { partner_rate_ppb: 990_000_000 })], bare)).toMatchObject({
            route: { rates: [990_000_000, null] },
        });
    });

    it('goes through a partner this ledger lists open, and takes no answer about another chain', () => {
        // The node names a partner this ledger holds no open corridor to: skipped for the next one.
        const answered = views(routeView(DEST, [via('edet-closed'), via(PARTNER)]));
        expect(planRoute(DEST, [], OURS, [open('edet-closed', { status: 'closed' }), open(PARTNER)], answered)).toMatchObject({
            route: { partner: PARTNER, route: [DEST] },
        });
        // A view that answers for another chain is no answer.
        const misfiled = new Map<string, RouteView | null>([[DEST, routeView('elsewhere', [via(PARTNER)])]]);
        expect(planRoute(DEST, [], OURS, [open(PARTNER)], misfiled)).toEqual({ kind: 'none' });
    });

    it('goes through a hub the code names that this ledger has a corridor to: route [chain]', () => {
        const none = views(routeView(DEST));
        expect(planRoute(DEST, [HUB], OURS, [open(HUB, { row: 11, partner_rate_ppb: 980_000_000 })], none)).toEqual({
            kind: 'route',
            // What the hub's own mirror pays per one of its units is nothing this node reads.
            route: { partner: HUB, row: 11, route: [DEST], to: DEST, rates: [980_000_000, null] },
        });
    });

    it('reaches a hub through a partner that forwards to it: route [hub, chain]', () => {
        const corridors = [open(PARTNER, { row: 5 })];
        const none = views(routeView(DEST));
        // Nothing reaches the chain itself, so the hub's way is asked for.
        expect(planRoute(DEST, [HUB], OURS, corridors, none)).toEqual({ kind: 'ask', to: HUB });
        const both = views(routeView(DEST), routeView(HUB, [via(PARTNER, { partner_rate_ppb: 980_000_000, onward_rate_ppb: 1_000_000_000 })]));
        expect(planRoute(DEST, [HUB], OURS, corridors, both)).toEqual({
            kind: 'route',
            route: { partner: PARTNER, row: 5, route: [HUB, DEST], to: DEST, rates: [980_000_000, 1_000_000_000, null] },
        });
    });

    it('prefers a hub reached directly to one reached through a partner, whatever the code’s order', () => {
        const corridors = [open(PARTNER), open('edet-hub-b', { row: 12 })];
        const answered = views(routeView(DEST), routeView(HUB, [via(PARTNER)]));
        expect(planRoute(DEST, [HUB, 'edet-hub-b'], OURS, corridors, answered)).toMatchObject({
            route: { partner: 'edet-hub-b', route: [DEST] },
        });
    });

    it('goes two partners deep when the partner reaches the chain through one of its own: route [next, chain]', () => {
        const corridors = [open(PARTNER, { row: 5, partner_rate_ppb: 990_000_000 })];
        const answered = views(
            routeView(DEST, [via(PARTNER, { next: NEXT, partner_rate_ppb: 980_000_000, next_rate_ppb: 1_100_000_000, onward_rate_ppb: 1_200_000_000 })]),
        );
        expect(planRoute(DEST, [], OURS, corridors, answered)).toEqual({
            kind: 'route',
            route: { partner: PARTNER, row: 5, route: [NEXT, DEST], to: DEST, rates: [980_000_000, 1_100_000_000, 1_200_000_000] },
        });
        // A rate the node has not seen is unseen; the partner's falls back to `/corridors`.
        const bare = views(routeView(DEST, [via(PARTNER, { next: NEXT })]));
        expect(planRoute(DEST, [], OURS, corridors, bare)).toMatchObject({
            route: { route: [NEXT, DEST], rates: [990_000_000, null, null] },
        });
    });

    it('reaches a hub two partners deep: route [next, hub, chain], the chain’s own rate unread', () => {
        const corridors = [open(PARTNER, { row: 5 })];
        const none = views(routeView(DEST));
        expect(planRoute(DEST, [HUB], OURS, corridors, none)).toEqual({ kind: 'ask', to: HUB });
        const both = views(
            routeView(DEST),
            routeView(HUB, [via(PARTNER, { next: NEXT, partner_rate_ppb: 980_000_000, next_rate_ppb: 1_100_000_000, onward_rate_ppb: 1_200_000_000 })]),
        );
        expect(planRoute(DEST, [HUB], OURS, corridors, both)).toEqual({
            kind: 'route',
            route: { partner: PARTNER, row: 5, route: [NEXT, HUB, DEST], to: DEST, rates: [980_000_000, 1_100_000_000, 1_200_000_000, null] },
        });
    });

    it('prefers the fewest hops: a level-1 route to a hub beats a level-2 route to the chain', () => {
        const corridors = [open(PARTNER, { row: 5 }), open(HUB, { row: 11 })];
        // The chain is reached two deep through PARTNER, but the hub is open here: [chain] through the hub.
        const answered = views(routeView(DEST, [via(PARTNER, { next: NEXT })]));
        expect(planRoute(DEST, [HUB], OURS, corridors, answered)).toMatchObject({ route: { partner: HUB, route: [DEST] } });
        // A partner forwarding to the chain beats a partner reaching it two deep, whatever the order of the view.
        const both = views(routeView(DEST, [via(PARTNER, { next: NEXT }), via('edet-other')]));
        expect(planRoute(DEST, [], OURS, [open(PARTNER, { row: 5 }), open('edet-other', { row: 6 })], both)).toMatchObject({
            route: { partner: 'edet-other', route: [DEST] },
        });
    });

    it('orders the two-chain routes: [next, chain] first, then [hub, chain], and [next, hub, chain] last', () => {
        const corridors = [open(PARTNER, { row: 5 }), open('edet-p2', { row: 6 })];
        // A chain reached two deep is preferred to a hub reached through a partner: both are two chains, the chain's own view is read first.
        const deepChain = views(routeView(DEST, [via(PARTNER, { next: NEXT })]), routeView(HUB, [via('edet-p2')]));
        expect(planRoute(DEST, [HUB], OURS, corridors, deepChain)).toMatchObject({ route: { partner: PARTNER, route: [NEXT, DEST] } });
        // A hub reached by a partner that forwards to it beats one reached two deep, though the deep one is listed first.
        const hubs = views(
            routeView(DEST),
            routeView(HUB, [via(PARTNER, { next: NEXT }), via('edet-p2')]),
        );
        expect(planRoute(DEST, [HUB], OURS, corridors, hubs)).toMatchObject({ route: { partner: 'edet-p2', route: [HUB, DEST] } });
        // A hub two deep is still asked for after the first hub forwards nothing, in the code's order.
        const hub2 = 'edet-hub-b';
        const lazy = views(routeView(DEST), routeView(HUB, [via(PARTNER, { next: NEXT })]));
        expect(planRoute(DEST, [HUB, hub2], OURS, corridors, lazy)).toEqual({ kind: 'ask', to: hub2 });
        const all = views(routeView(DEST), routeView(HUB, [via(PARTNER, { next: NEXT })]), routeView(hub2));
        expect(planRoute(DEST, [HUB, hub2], OURS, corridors, all)).toMatchObject({ route: { partner: PARTNER, route: [NEXT, HUB, DEST] } });
    });

    it('skips a next that is ours, the partner, the hub or the chain, and one that is no chain id', () => {
        const corridors = [open(PARTNER, { row: 5 })];
        for (const next of [OURS, PARTNER, DEST, 'not a chain']) {
            const answered = views(routeView(DEST, [via(PARTNER, { next })]));
            expect(planRoute(DEST, [], OURS, corridors, answered)).toEqual({ kind: 'none' });
        }
        // The next entry is tried instead.
        const second = views(routeView(DEST, [via(PARTNER, { next: OURS }), via(PARTNER, { next: NEXT })]));
        expect(planRoute(DEST, [], OURS, corridors, second)).toMatchObject({ route: { route: [NEXT, DEST] } });
        // Through a hub: a next that is the hub, the chain, the partner or ours cannot stand.
        for (const next of [OURS, PARTNER, HUB, DEST]) {
            const answered = views(routeView(DEST), routeView(HUB, [via(PARTNER, { next })]));
            expect(planRoute(DEST, [HUB], OURS, corridors, answered)).toEqual({ kind: 'none' });
        }
        // A next that is no string is no entry; a level-2 entry is no level-1 answer.
        const garbage = views(routeView(DEST, [via(PARTNER, { next: 7 as unknown as string })]));
        expect(planRoute(DEST, [], OURS, corridors, garbage)).toEqual({ kind: 'none' });
        expect(routeStands([NEXT, HUB, DEST], PARTNER, OURS)).toBe(true);
        expect(routeStands([NEXT, HUB, DEST, 'edet-far'], PARTNER, OURS)).toBe(false);
    });

    it('finds none where nothing reaches the chain or any hub', () => {
        const answered = views(routeView(DEST), routeView(HUB));
        expect(planRoute(DEST, [HUB], OURS, [open(PARTNER)], answered)).toEqual({ kind: 'none' });
        expect(planRoute(DEST, [HUB], OURS, [open(PARTNER)], new Map([[DEST, null], [HUB, null]]))).toEqual({ kind: 'none' });
    });

    it('never routes on this ledger’s own partner_forwarding, which says who forwards TO it', () => {
        const forwardsToUs = [open(PARTNER, { partner_forwarding: true })];
        expect(planRoute(DEST, [], OURS, forwardsToUs, views(routeView(DEST)))).toEqual({ kind: 'none' });
    });

    it('skips a hub that is this chain, the chain paid, or no chain id, and builds no route that cannot stand', () => {
        const answered = views(routeView(DEST));
        expect(planRoute(DEST, [OURS, DEST, 'not a chain'], OURS, [open(OURS), open(PARTNER)], answered)).toEqual({ kind: 'none' });
        // A partner that is the hub itself cannot carry [hub, chain] (the partner named in its own route).
        const loop = views(routeView(DEST), routeView(HUB, [via(HUB)]));
        expect(planRoute(DEST, [HUB], OURS, [open(PARTNER), open(HUB, { status: 'closed' })], loop)).toEqual({ kind: 'none' });
        expect(routeStands([DEST], PARTNER, OURS)).toBe(true);
        expect(routeStands([HUB, DEST], PARTNER, OURS)).toBe(true);
        expect(routeStands([DEST, DEST], PARTNER, OURS)).toBe(false);
        expect(routeStands([PARTNER], PARTNER, OURS)).toBe(false);
        expect(routeStands([OURS], PARTNER, OURS)).toBe(false);
        expect(routeStands(['a', 'b', 'c', 'd'], PARTNER, OURS)).toBe(false);
        expect(routeStands(['a b'], PARTNER, OURS)).toBe(false);
        expect(routeStands(['x'.repeat(257)], PARTNER, OURS)).toBe(false);
    });

    it('is what a scanned code is paid along, the form asking each view once in turn', () => {
        const secret = new Uint8Array(32).fill(9);
        const inv = mintInvite(secret, DEST, 1_900_000_000);
        const code = parsePayInput(buildPayQrPayload(DEST, addressOfKey(DEST, inv.keyHex), inv, null, [HUB]))!;
        // The node: nothing forwards to DEST, PARTNER forwards to HUB.
        const node: Record<string, RouteView> = { [DEST]: routeView(DEST), [HUB]: routeView(HUB, [via(PARTNER)]) };
        const read = new Map<string, RouteView | null>();
        const asked: string[] = [];
        let d = foreignPay(code, OURS, [open(PARTNER)], true, read);
        while (d.kind === 'searching') {
            asked.push(d.ask);
            read.set(d.ask, node[d.ask] ?? null);
            d = foreignPay(code, OURS, [open(PARTNER)], true, read);
        }
        expect(asked).toEqual([DEST, HUB]);
        expect(d).toMatchObject({ kind: 'corridor', partner: PARTNER, row: 5, route: [HUB, DEST], to: DEST, keyHex: inv.keyHex });
        // And the send carries that route.
        if (d.kind !== 'corridor') return;
        const plan = txBuilders.corridorSend({ sender: 1, partner: d.partner, beneficiary: Array(32).fill(1), amount: 5, maturityEpochs: 0, route: d.route });
        expect(plan.tx).toMatchObject({ CorridorSend: { partner: PARTNER, route: [HUB, DEST] } });
    });
});

describe('what arrives at the end of a route', () => {
    const t = (_key: string, o?: { values?: Record<string, unknown>; default?: string }) => o?.default ?? _key;
    const fmt = (n: number, d?: number) => n.toFixed(d ?? 2);

    it('is the chain of floors at each rate on the way, as each ledger forms its own', () => {
        expect(payThrough(100, [980_000_000, 1_500_000_000])).toBe(147);
        // 0.07: floor(7 × 0.999999999) = 6, floor(6 × 2) = 12; one floor of the product would give 13.
        expect(payThrough(0.07, [RATE_ONE_PPB - 1, 2 * RATE_ONE_PPB])).toBe(0.12);
        expect(payThrough(0.07, [RATE_ONE_PPB - 1])).toBe(0.06);
        // One rate is what a direct payment pays there.
        expect(payThrough(100, [980_000_000])).toBe(payThere(100, 980_000_000));
    });

    it('is not known where any rate on the way is unseen, and is said so', () => {
        expect(payThrough(100, [980_000_000, null])).toBeNull();
        expect(payThrough(0, [980_000_000])).toBeNull();
        expect(payThrough(100, [])).toBeNull();
        expect(payThereText(100, [980_000_000, null], t, fmt)).toBe(
            'This node has not seen every rate on the way, so what arrives there is not known here.',
        );
        expect(payThereText(100, [980_000_000, 1_500_000_000], t, fmt)).toBe(
            '100.00 here pays about 147.00 there, at the rates this node last saw on the way',
        );
        // A direct payment's line is the one it always was.
        expect(payThereText(100, [980_000_000], t, fmt)).toBe('100.00 here pays about 98.00 there, as this node last saw it');
    });

    it('shows the way on the form', () => {
        expect(routeText(PARTNER, [], t)).toBeNull();
        expect(routeText(HUB, [DEST], t)).toBe('Through edet-hub, to edet-dest');
        expect(routeText(PARTNER, [HUB, DEST], t)).toBe('Through edet-partner, then edet-hub, to edet-dest');
        const corridor = (en as unknown as { corridor: Record<string, string> }).corridor;
        expect(corridor.routeViaHubs).toBe('Through {partner}, then {hubs}, to {chain}');
        expect(corridor.noRoute).toContain('no route to {chain}');
    });
});

describe('a routed send, followed by its number', () => {
    const t = (key: string, o?: { values?: Record<string, unknown>; default?: string }) => o?.default ?? key;

    it('reads "Sent to <last chain> through <partner>", its statuses unchanged', () => {
        expect(sendHeadText({ partner: HUB, route: [DEST] }, t)).toBe('Sent to edet-dest through edet-hub');
        expect(sendHeadText({ partner: PARTNER, route: [HUB, DEST] }, t)).toBe('Sent to edet-dest through edet-partner, edet-hub');
        // A node that serves no route: the partner's own member.
        expect(sendHeadText({ partner: PARTNER }, t)).toBe('Sent to edet-partner');
        expect(sendDestination({ partner: PARTNER, route: [HUB, DEST] })).toBe(DEST);
        expect(sendDestination({ partner: PARTNER, route: [] })).toBe(PARTNER);
        // Waiting on the partner: the word this ledger waits for is the partner's.
        expect(sendStatusText('sent', HUB, t)).toBe('Waiting on edet-hub');
        const corridor = (en as unknown as { corridor: Record<string, string> }).corridor;
        expect(corridor.sentToVia).toBe('Sent to {chain} through {via}');
    });

    it('names a hub’s forward by where it came from, never as the member’s own', () => {
        expect(sendHeadText({ partner: DEST, route: [], forwarded_from: { partner: 'edet-origin', n: 4 } }, t)).toBe(
            'Forwarded to edet-dest from edet-origin',
        );
    });
});

describe('a payment arriving that goes on, or that was carried on', () => {
    const deps = {
        t: (_k: string, o?: { default?: string }) => o?.default ?? _k,
        nameOf: (id: number | null | undefined) => `M${id}`,
        fmt: (n: number) => n.toFixed(2),
        dateOf: (epoch: number) => `D${epoch}`,
        epoch: 100,
        coverHorizon: 365,
    };
    const routed = () => mirrorEntry(mirrorTx({ evidence: evidenceOf(pageOf(3, [sendRow({ route: [DEST] })])) }));
    const forwarded = () =>
        mirrorEntry(mirrorTx({ evidence: evidenceOf(pageOf(3, [sendRow({ forwarded_from: { partner: 'edet-origin', n: 41 } })])) }));

    it('is never offered as a mirror where its row goes on past this ledger (ET-COR-005)', () => {
        const read = readMirror(routed(), ME, OURS);
        expect(read).toEqual({ ok: false, problem: 'route' });
        // So neither a hand nor the rule signs it.
        expect(entryTrade(routed(), ME, OURS, [corridorRow()])).toBeNull();
    });

    it('is read as any mirror where the partner forwarded it, and names where it came from', () => {
        const read = readMirror(forwarded(), ME, OURS);
        expect(read).toMatchObject({ ok: true, mirror: { partner: PARTNER, n: 3, forwardedFrom: { partner: 'edet-origin', n: 41 } } });
        expect(entryTrade(forwarded(), ME, OURS, [corridorRow()])).not.toBeNull();
        const s = txSummary(forwarded().tx, { ...deps, me: 1, mirrorPaidMinor: PAID_MINOR });
        expect(s).toContain(
            "You are paid 41.65 for a payment of 42.50 edet-partner units forwarded by edet-partner from edet-origin, at this community's rate",
        );
        // The sender row on the partner is its corridor row, nobody's name.
        expect(s).not.toContain('member 12');
        expect(txSummary(forwarded().tx, { ...deps, me: 2, mirrorPaidMinor: PAID_MINOR })).toContain(
            'M1 is paid 41.65 for a payment of 42.50 edet-partner units forwarded by edet-partner from edet-origin',
        );
        expect(txSummary(forwarded().tx, { ...deps, me: 1, mirrorPaidMinor: null })).toContain(
            'A payment of 42.50 edet-partner units forwarded by edet-partner from edet-origin through the corridor',
        );
    });

    it('names a routed send and a hub’s forward in a summary', () => {
        const send = txBuilders.corridorSend({ sender: 1, partner: PARTNER, beneficiary: Array(32).fill(1), amount: 5, maturityEpochs: 0, route: [HUB, DEST] });
        expect(txSummary(send.tx, deps)).toBe('Send 5.00 to edet-dest through edet-partner, edet-hub');
        const direct = txBuilders.corridorSend({ sender: 1, partner: PARTNER, beneficiary: Array(32).fill(1), amount: 5, maturityEpochs: 0, route: [] });
        expect(txSummary(direct.tx, deps)).toBe('Send 5.00 through the corridor to edet-partner');
        const forward = { CorridorForward: { partner: PARTNER, n: 7, evidence: evidenceOf(pageOf(7, [sendRow({ n: 7 })])) } };
        expect(txSummary(forward, deps)).toBe('Forward payment #7 from edet-partner on to the next community of its route');
    });

    it('has words for every refusal a route can meet', () => {
        const errors = (en as { errors: Record<string, string> }).errors;
        expect(errors['ET-COR-015']).toContain('does not forward to');
        expect(errors['ET-COR-016']).toContain('That route cannot stand');
    });
});

describe('the pay code names the communities that forward to mine', () => {
    const secret = new Uint8Array(32).fill(9);
    const inv = mintInvite(secret, OURS, 1_900_000_000);
    const address = addressOfKey(OURS, inv.keyHex);

    it('lists the partners whose own dial forwards to this ledger, open here, in id order, eight at most', () => {
        const rows = [
            corridorRow({ partner: 'edet-c', partner_forwarding: true }),
            corridorRow({ partner: 'edet-a', partner_forwarding: true }),
            corridorRow({ partner: 'edet-b', partner_forwarding: false }),
            corridorRow({ partner: 'edet-d', partner_forwarding: null }),
            corridorRow({ partner: 'edet-e', partner_forwarding: true, status: 'closed' }),
        ];
        expect(payHubs(rows)).toEqual(['edet-a', 'edet-c']);
        expect(payHubs(null)).toEqual([]);
        const many = Array.from({ length: 12 }, (_, i) => corridorRow({ partner: `edet-${String(i).padStart(2, '0')}`, partner_forwarding: true }));
        expect(payHubs(many)).toHaveLength(MAX_PAY_HUBS);
        expect(payHubs(many)[0]).toBe('edet-00');
    });

    it('travels in the code and is read back as it was written', () => {
        const payload = buildPayQrPayload(OURS, address, inv, null, ['edet-a', 'edet-c']);
        expect(payload).toContain('h=edet-a%2Cedet-c');
        expect(parsePayInput(payload)!.hubs).toEqual(['edet-a', 'edet-c']);
        // Absent where no community forwards here.
        const none = buildPayQrPayload(OURS, address, inv);
        expect(none).not.toContain('h=');
        expect(parsePayInput(none)!.hubs).toEqual([]);
    });

    it('drops a hub that is no chain id, a repeat, and any past eight, never the code', () => {
        const base = buildPayQrPayload(OURS, address, inv);
        const parsed = parsePayInput(`${base}&h=${encodeURIComponent('edet-a,a b,,edet-a,edet-b')}`)!;
        expect(parsed.hubs).toEqual(['edet-a', 'edet-b']);
        expect(parsed.invite).not.toBeNull();
        const ten = Array.from({ length: 10 }, (_, i) => `edet-${i}`).join(',');
        expect(parsePayInput(`${base}&h=${encodeURIComponent(ten)}`)!.hubs).toHaveLength(MAX_PAY_HUBS);
    });
});

describe('a corridor’s forwarding, as a vote carries it', () => {
    const t = (_key: string, o?: { values?: Record<string, unknown>; default?: string }) => o?.default ?? _key;

    it('is built into an opening and a repointing, and switched on its own', () => {
        const set: [number[], number][] = [[Array(32).fill(0xe1), 3]];
        expect(proposalKinds.openCorridor(PARTNER, set, 4, 100, true)).toEqual({
            OpenCorridor: { partner_chain_id: PARTNER, partner_set: set, partner_height: 4, partner_unit: 100, forwarding: true },
        });
        expect(proposalKinds.repointCorridor(PARTNER, 'edet-partner-2', set, 4, 100, false)).toMatchObject({
            RepointCorridor: { new_chain_id: 'edet-partner-2', forwarding: false },
        });
        expect(proposalKinds.corridorForwards(PARTNER, true)).toEqual({ CorridorForwards: { partner_chain_id: PARTNER, forwarding: true } });
    });

    it('is named on the proposals list as the switch it is', () => {
        expect(forwardsKindText({ type: 'corridor_forwards', partner_chain_id: PARTNER, forwarding: true }, t)).toBe(
            'Forward payments onward to edet-partner',
        );
        expect(forwardsKindText({ type: 'corridor_forwards', partner_chain_id: PARTNER, forwarding: false }, t)).toBe(
            'Stop forwarding payments onward to edet-partner',
        );
    });

    it('is said on an opening’s and a repointing’s card, of the chain the corridor leads to', () => {
        expect(proposalForwardingText({ type: 'open_corridor', partner_chain_id: PARTNER, forwarding: true }, t)).toBe(
            'It forwards payments onward to edet-partner.',
        );
        expect(
            proposalForwardingText({ type: 'repoint_corridor', partner_chain_id: PARTNER, new_chain_id: 'edet-partner-2', forwarding: false }, t),
        ).toBe('It does not forward payments onward to edet-partner-2.');
        // A kind with no dial, or a node that serves none, says nothing.
        expect(proposalForwardingText({ type: 'open_corridor', partner_chain_id: PARTNER }, t)).toBeNull();
        expect(proposalForwardingText({ type: 'corridor_rate', partner_chain_id: PARTNER, forwarding: true }, t)).toBeNull();
        const governance = (en as unknown as { governance: { summary: string } }).governance;
        // The class explainer names the switch at more than the half.
        expect(governance.summary).toContain("more than half for most, a corridor's rate and its forwarding among them");
    });
});
