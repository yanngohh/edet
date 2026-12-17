/**
 * **A local name is filed under the chain it was given on.** Member 3 of one
 * chain and member 3 of another are two people; on the rig every wallet
 * carried its names from one chain onto the next and labelled strangers with
 * them. Mutations that bite: key `nicknamesByChain` by id alone and the first
 * case shows Ada on both chains; drop the adoption and a device upgraded with
 * names kept the old way loses them all.
 */
import { beforeEach, describe, expect, it } from 'vitest';
import { get } from 'svelte/store';

import { nameChain, nicknames, nicknamesByChain, setNickname } from '../names';

beforeEach(() => {
    window.localStorage.clear();
    nicknamesByChain.set({});
    nameChain.set('');
});

describe('names per chain', () => {
    it('shows a name on the chain it was given on and on no other', () => {
        nameChain.set('chain-a');
        setNickname(3, 'Ada');
        expect(get(nicknames)[3]).toBe('Ada');
        nameChain.set('chain-b');
        expect(get(nicknames)[3]).toBeUndefined();
        setNickname(3, 'Bob');
        expect(get(nicknames)[3]).toBe('Bob');
        nameChain.set('chain-a');
        expect(get(nicknames)[3]).toBe('Ada');
        expect(get(nicknamesByChain)).toEqual({ 'chain-a': { 3: 'Ada' }, 'chain-b': { 3: 'Bob' } });
    });

    it('forgets a name on an empty one, and the chain once it names nobody', () => {
        nameChain.set('chain-a');
        setNickname(4, 'Ada');
        setNickname(4, '   ');
        expect(get(nicknames)[4]).toBeUndefined();
        expect(get(nicknamesByChain)).toEqual({});
    });

    it('persists by chain and reads back', () => {
        nameChain.set('chain-a');
        setNickname(5, 'Ada');
        expect(JSON.parse(window.localStorage.getItem('edet-names-by-chain') ?? '{}')).toEqual({ 'chain-a': { 5: 'Ada' } });
    });

    it('adopts names kept before the filing into the first chain read, once', () => {
        window.localStorage.setItem('edet-names', JSON.stringify({ 7: 'Old Ada', 8: 'Old Bob' }));
        nicknamesByChain.set({ 'chain-a': { 7: 'Ada' } });
        // Nothing is adopted while no chain is known.
        nameChain.set('');
        expect(get(nicknamesByChain)).toEqual({ 'chain-a': { 7: 'Ada' } });
        // The first chain read takes them; a name already held there wins.
        nameChain.set('chain-a');
        expect(get(nicknamesByChain)).toEqual({ 'chain-a': { 7: 'Ada', 8: 'Old Bob' } });
        expect(window.localStorage.getItem('edet-names')).toBeNull();
        // The next chain does not get them again.
        nameChain.set('chain-b');
        expect(get(nicknames)).toEqual({});
    });
});
