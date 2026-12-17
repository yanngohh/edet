/**
 * The member list a KEY WITH NO ACCOUNT reads is the anonymous one: the node
 * publishes id/address/status and no `keys` (`disclose::member_row_with`).
 * `memberKeyOf` derives from that list inside the poll that notices the
 * key's first trade land, so a throw on a row without `keys` stops the
 * device ever learning it was seated.
 */
import { beforeEach, describe, expect, it } from 'vitest';
import { get } from 'svelte/store';

// Imported once, at collection: a module graph imported cold inside a test
// spends that test's time limit on the box's load, and a loaded box timed one
// out. Each test sets the two stores it reads, and they are emptied here.
import * as node from '../node';
import { addressOfKey } from '../invite';
import { isMemberKey } from '../memberKeys';

beforeEach(() => {
    window.localStorage.clear();
    node.membersList.set([]);
    node.networkView.set(null);
});

describe('memberKeyOf', () => {
    it('reads a list whose rows carry no keys, naming nobody', () => {
        node.membersList.set([
            { id: 0, address: '0x' + '0'.repeat(40), status: 'active' },
            { id: 1, address: '0x' + '1'.repeat(40), status: 'active' },
        ] as any);
        const keyOf = get(node.memberKeyOf);
        expect(keyOf(0)).toBeNull();
        expect(keyOf(1)).toBeNull();
    });

    it('names the primary key of the rows that carry one', () => {
        const k = 'ab'.repeat(32);
        node.membersList.set([
            { id: 0, address: '0x' + '0'.repeat(40), status: 'active' },
            { id: 1, address: '0x' + '1'.repeat(40), status: 'active', keys: [k, 'cd'.repeat(32)] },
        ] as any);
        const keyOf = get(node.memberKeyOf);
        expect(keyOf(0)).toBeNull();
        expect(keyOf(1)).toBe(k);
    });
});

/**
 * **Whose key a held slot is, on a list that serves no keys** (an anonymous
 * read): an account's address is fixed when it is seated, from the chain and
 * the key it was seated with, and a guardian rotation keeps it. So a key's own
 * address on the row says the key is the row's; on ANOTHER row it says the key
 * is that account's; and any other address says nothing, since a rotated
 * account's current key derives no address at all and a slot held back on that
 * reading would never sign a credential again.
 */
describe('the ledger’s word on a held slot, by address', () => {
    it('is the row’s where the key derives its address, another’s where it derives another row’s, and unknown otherwise', () => {
        const chain = 'edet-dev';
        node.networkView.set({ chain_id: chain } as any);
        const mine = 'ab'.repeat(32);
        const theirs = 'cd'.repeat(32);
        node.membersList.set([
            { id: 4, address: addressOfKey(chain, mine), status: 'active' },
            { id: 7, address: addressOfKey(chain, theirs), status: 'active' },
            { id: 9, address: addressOfKey(chain, 'ef'.repeat(32)), status: 'active' },
        ] as any);
        expect(isMemberKey(4, mine)).toBe(true);
        // A slot filed under 4 holding the key member 7 was seated with.
        expect(isMemberKey(4, theirs)).toBe(false);
        // A key no address on the list derives from: maybe 9's after a rotation.
        expect(isMemberKey(9, '01'.repeat(32))).toBeNull();
        // The same key's address on another chain is not this row's.
        node.networkView.set({ chain_id: 'edet-other' } as any);
        expect(isMemberKey(4, mine)).toBeNull();
        // Where keys are served they decide, whatever the address.
        node.membersList.set([{ id: 4, address: addressOfKey(chain, mine), status: 'active', keys: [theirs] }] as any);
        expect(isMemberKey(4, mine)).toBe(false);
        expect(isMemberKey(4, theirs)).toBe(true);
    });
});
