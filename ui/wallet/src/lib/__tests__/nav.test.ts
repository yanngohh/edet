/**
 * The drawer lists where a member ACTS, and Network and Help for every
 * member. Governance is a place to act for a seed member and a validator, and
 * read-only for everybody else, who reads it inside Community; the network's
 * status is a section of its own, Settings only the choices.
 */
import { describe, expect, it } from 'vitest';

import { get } from 'svelte/store';

import { drawerSections, glossaryRequest, governsFromDrawer, openGlossary, roleOf, SECTION, sectionRequest } from '../nav';
import type { MemberDetail } from '../api';

const DUST = 0.01;
const ordinary = { seedMember: false, validator: false };

describe('the drawer', () => {
    it('lists governance for a seed member and for a validator', () => {
        expect(drawerSections({ seedMember: true, validator: false })).toContain(SECTION.governance);
        expect(drawerSections({ seedMember: false, validator: true })).toContain(SECTION.governance);
    });

    it('leaves governance to Community for everybody else', () => {
        expect(drawerSections(ordinary)).not.toContain(SECTION.governance);
        expect(governsFromDrawer(ordinary)).toBe(false);
    });

    it('lists Network and Help for every member, and never a retired id', () => {
        for (const role of [ordinary, { seedMember: true, validator: true }]) {
            expect(drawerSections(role)).toContain(SECTION.network);
            expect(drawerSections(role)).toContain(SECTION.help);
            expect(drawerSections(role)).not.toContain(6);
            expect(drawerSections(role)).not.toContain(9);
        }
    });

    it('keeps the order the tour and the ids expect: network, settings, then help last', () => {
        expect(SECTION.network).toBe(12);
        expect(SECTION.help).toBe(13);
        expect(drawerSections(ordinary)).toEqual([0, 11, 1, 2, 3, 4, 5, 12, 10, 13]);
        expect(drawerSections({ seedMember: true, validator: false })).toEqual([0, 11, 1, 2, 3, 4, 5, 8, 12, 10, 13]);
    });

    it('lists Node after Network only where a node is set up on this computer', () => {
        expect(SECTION.node).toBe(14);
        expect(drawerSections(ordinary)).not.toContain(SECTION.node);
        expect(drawerSections(ordinary, false)).not.toContain(SECTION.node);
        expect(drawerSections(ordinary, true)).toEqual([0, 11, 1, 2, 3, 4, 5, 12, 14, 10, 13]);
        expect(drawerSections({ seedMember: false, validator: true }, true)).toEqual([0, 11, 1, 2, 3, 4, 5, 8, 12, 14, 10, 13]);
    });
});

describe('a word of the glossary', () => {
    it('opens Help at that word', () => {
        openGlossary('capacity');
        expect(get(sectionRequest)).toBe(SECTION.help);
        expect(get(glossaryRequest)).toBe('capacity');
        sectionRequest.set(null);
        glossaryRequest.set(null);
    });
});

describe('a role', () => {
    it('is read off the member: a seed above dust, voting power', () => {
        const seed = { seed: { declared: 100, committed: 0 }, is_validator: false } as Pick<MemberDetail, 'seed' | 'is_validator'>;
        expect(roleOf(seed, DUST)).toEqual({ seedMember: true, validator: false });
        expect(roleOf({ is_validator: true } as Pick<MemberDetail, 'seed' | 'is_validator'>, DUST)).toEqual({ seedMember: false, validator: true });
        // Not loaded yet, or no account: an ordinary reader.
        expect(roleOf(null, DUST)).toEqual(ordinary);
        expect(roleOf(undefined, DUST)).toEqual(ordinary);
    });
});
