/**
 * **An identity's own figures are kept, and shown while no node answers.**
 *
 * The poll's reads of the acting member's own detail and the contracts it is
 * a party to are kept per identity and chain, and only those rows; offline,
 * an identity not read since the app opened is shown what was kept for it,
 * dated on the ribbon by the older of that and the network's last read. Where
 * nothing was kept the identity reads as not read; another identity's detail
 * is never shown as its own; and a list left over from before the identity
 * changed is not taken for its read.
 *
 * **Sealed at rest.** What is stored opens only with the secret of the
 * identity it was kept for, and only under its own filing; with no secret
 * held nothing is kept or read; a record an earlier build left unsealed is
 * removed where it is found; a record that does not open is nothing kept.
 *
 * Mutations that bite: keep the whole list (another member's row is kept);
 * file it under the key alone (the second identity reads the first's); leave
 * out the restore (offline the wallet reads nothing); keep the restored
 * figures as a fresh read (the time kept moves forward); date the ribbon by
 * the network's read alone; store the figures unsealed (the stored record
 * names them); seal without the filing as associated data (a record moved to
 * another chain opens); leave an unsealed record in place (it stays readable).
 */
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { get } from 'svelte/store';

import { currentActorId, keyring } from '../actors';
import type { ContractView, MemberDetail } from '../api';
import { filingOf, fileUnder } from '../filing';
import { keepOwn, keptOwnOf, ownContracts, ownRead, readAsOf, startKeptOwn } from '../kept';
import { contractsList, membersList, myMember, nodeUp } from '../node';
import { LAST_READ_REWRITE_MS, lastRead } from '../offline';

const detail = (id: number, balance = 10): MemberDetail => ({ id, address: `0x${'4'.repeat(40)}`, balance, debt: 0, owes: [], owed: [] }) as never;
const row = (id: number, debtor: number, creditor: number): ContractView => ({ id, debtor, creditor, outstanding: 5 }) as never;

const secret = (b: number) => Array.from({ length: 32 }, () => b);

let stop: (() => void) | null = null;

beforeEach(() => {
    window.localStorage.clear();
    membersList.set([]);
    keyring.set({ 4: secret(4), 7: secret(7) });
    currentActorId.set(4);
    myMember.set(null);
    contractsList.set([]);
    ownRead.set(null);
    lastRead.set(null);
    nodeUp.set(true);
});

afterEach(() => {
    stop?.();
    stop = null;
    nodeUp.set(true);
    keyring.set({});
});

describe('keepOwn', () => {
    it("keeps the member's own detail and only the rows it is a party to", () => {
        const f = filingOf(4)!;
        expect(keepOwn(f, detail(4), [row(1, 4, 9), row(2, 9, 4), row(3, 8, 9)], 1_000)).toBe(true);
        const kept = keptOwnOf(f)!;
        expect(kept.member.id).toBe(4);
        expect(kept.contracts.map((c) => c.id)).toEqual([1, 2]);
        expect(kept.at).toBe(1_000);
    });

    it("keeps nothing of another member's detail, and nothing for another identity", () => {
        expect(keepOwn(filingOf(4)!, detail(7), [], 1_000)).toBe(false);
        keepOwn(filingOf(4)!, detail(4), [], 1_000);
        expect(keptOwnOf(filingOf(7)!)).toBeNull();
    });

    it('writes again when a figure moved, or once the rewrite interval has passed', () => {
        const f = filingOf(4)!;
        keepOwn(f, detail(4), [], 1_000);
        expect(keepOwn(f, detail(4), [], 2_000)).toBe(false);
        expect(keepOwn(f, detail(4, 11), [], 3_000)).toBe(true);
        expect(keepOwn(f, detail(4, 11), [], 3_000 + LAST_READ_REWRITE_MS)).toBe(true);
        expect(keptOwnOf(f)!.at).toBe(3_000 + LAST_READ_REWRITE_MS);
    });

    it('filters by party', () => {
        expect(ownContracts([row(1, 4, 9), row(2, 8, 9)], 4).map((c) => c.id)).toEqual([1]);
    });
});

describe('the kept record at rest', () => {
    const KEPT_KEY = 'edet.keptOwn';
    const ADDRESS = `0x${'4'.repeat(40)}`;
    const stored = () => window.localStorage.getItem(KEPT_KEY) ?? '';
    const sealedOf = (f: NonNullable<ReturnType<typeof filingOf>>) =>
        (JSON.parse(stored()).filed as Array<{ actor: number; chain: string; value: { v: number; nonce: string; box: string } }>).find(
            (e) => e.actor === f.actor && e.chain === f.chain,
        )!.value;

    it('names no figure in storage, and opens for the identity it was kept for', () => {
        const f = filingOf(4)!;
        keepOwn(f, detail(4, 4242.5), [row(31337, 4, 9)], 1_000);
        expect(stored()).not.toContain(ADDRESS.slice(2));
        expect(stored()).not.toContain('4242.5');
        expect(stored()).not.toContain('31337');
        expect(stored()).not.toContain('"member"');
        expect(keptOwnOf(f)!.member.balance).toBe(4242.5);
    });

    it('draws a fresh nonce on every write', () => {
        const f = filingOf(4)!;
        keepOwn(f, detail(4, 1), [], 1_000);
        const first = sealedOf(f).nonce;
        keepOwn(f, detail(4, 2), [], 2_000);
        expect(sealedOf(f).nonce).not.toBe(first);
    });

    it('with no secret held, keeps nothing and reads nothing', () => {
        const f = filingOf(4)!;
        keepOwn(f, detail(4), [], 1_000);
        // The vault locked: the ring is empty.
        keyring.set({});
        expect(filingOf(4)).toBeNull();
        expect(keptOwnOf(f)).toBeNull();
        const before = stored();
        expect(keepOwn(f, detail(4, 99), [], 9_000_000)).toBe(false);
        expect(stored()).toBe(before);
    });

    it("does not open as another identity's, nor under another chain", () => {
        const f = filingOf(4)!;
        keepOwn(f, detail(4), [], 1_000);
        const sealed = sealedOf(f);
        fileUnder(KEPT_KEY, filingOf(7)!, sealed);
        expect(keptOwnOf(filingOf(7)!)).toBeNull();
        // The same secret, the record moved to another chain's filing.
        const elsewhere = { ...f, chain: `${f.chain}-again` };
        fileUnder(KEPT_KEY, elsewhere, sealed);
        expect(keptOwnOf(elsewhere)).toBeNull();
    });

    it('removes a record an earlier build left unsealed, whoever it was filed under', () => {
        const plain = { member: detail(4, 42), contracts: [row(1, 4, 9)], at: 1_000 };
        fileUnder(KEPT_KEY, filingOf(4)!, plain);
        fileUnder(KEPT_KEY, filingOf(7)!, { ...plain, member: detail(7, 70) });
        expect(keptOwnOf(filingOf(4)!)).toBeNull();
        expect(stored()).not.toContain(ADDRESS.slice(2));
        expect(JSON.parse(stored()).filed).toEqual([]);
    });

    it('takes a record that does not open for nothing kept: offline, the identity reads as not read', () => {
        const f = filingOf(4)!;
        keepOwn(f, detail(4, 42), [row(1, 4, 9)], 1_000);
        const sealed = sealedOf(f);
        const flipped = (sealed.box[0] === '0' ? '1' : '0') + sealed.box.slice(1);
        fileUnder(KEPT_KEY, f, { ...sealed, box: flipped });
        expect(keptOwnOf(f)).toBeNull();
        stop = startKeptOwn();
        nodeUp.set(false);
        expect(get(myMember)).toBeNull();
        expect(get(ownRead)).toBeNull();
    });
});

describe('startKeptOwn', () => {
    it('keeps what the poll reads for the acting identity, and marks it read', () => {
        stop = startKeptOwn();
        contractsList.set([row(1, 4, 9), row(3, 8, 9)]);
        myMember.set(detail(4));
        expect(keptOwnOf(filingOf(4)!)!.contracts.map((c) => c.id)).toEqual([1]);
        expect(get(ownRead)).toMatchObject({ actor: 4, kept: false });
    });

    it('takes no list left from before the identity changed for its read', () => {
        stop = startKeptOwn();
        myMember.set(detail(4));
        // The list the app opened with: never read for this identity.
        expect(get(ownRead)).toBeNull();
        expect(keptOwnOf(filingOf(4)!)).toBeNull();
    });

    it('offline, shows an identity not read since the app opened what was kept, dated by the older read', () => {
        keepOwn(filingOf(4)!, detail(4, 42), [row(1, 4, 9)], 5_000);
        lastRead.set({ chain: 'x', view: {} as never, at: 9_000 });
        stop = startKeptOwn();
        nodeUp.set(false);
        expect(get(myMember)?.balance).toBe(42);
        expect(get(contractsList).map((c) => c.id)).toEqual([1]);
        expect(get(ownRead)).toEqual({ actor: 4, at: 5_000, kept: true });
        expect(get(readAsOf)).toBe(5_000);
        // Not kept again as a fresh read.
        expect(keptOwnOf(filingOf(4)!)!.at).toBe(5_000);
    });

    it('offline, with nothing kept, leaves the identity unread', () => {
        stop = startKeptOwn();
        nodeUp.set(false);
        expect(get(myMember)).toBeNull();
        expect(get(ownRead)).toBeNull();
    });

    it("offline, never shows another identity's detail as the acting one's", () => {
        keepOwn(filingOf(7)!, detail(7, 70), [row(5, 7, 9)], 6_000);
        stop = startKeptOwn();
        contractsList.set([row(1, 4, 9)]);
        myMember.set(detail(4));
        nodeUp.set(false);
        expect(get(myMember)?.id).toBe(4);
        currentActorId.set(7);
        expect(get(myMember)).toEqual(expect.objectContaining({ id: 7, balance: 70 }));
        currentActorId.set(4);
        // 4 was not read since the change: what was kept for it is shown.
        expect(get(myMember)?.id).toBe(4);
        expect(get(ownRead)).toMatchObject({ actor: 4, kept: true });
    });

    it('a node answering again replaces what was kept, and it is kept in turn', () => {
        keepOwn(filingOf(4)!, detail(4, 42), [row(1, 4, 9)], 5_000);
        stop = startKeptOwn();
        nodeUp.set(false);
        nodeUp.set(true);
        contractsList.set([row(1, 4, 9), row(2, 4, 8)]);
        myMember.set(detail(4, 43));
        expect(get(ownRead)).toMatchObject({ actor: 4, kept: false });
        const kept = keptOwnOf(filingOf(4)!)!;
        expect(kept.member.balance).toBe(43);
        expect(kept.contracts.map((c) => c.id)).toEqual([1, 2]);
    });
});
