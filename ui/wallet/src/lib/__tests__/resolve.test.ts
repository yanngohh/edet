import { describe, expect, it } from 'vitest';

import { arbiterFromScan, classifyAddressInput, withArbiterLine } from '../resolve';

describe('classifyAddressInput', () => {
    it('accepts wallet addresses with or without 0x, any case, padded', () => {
        const hex40 = 'AB'.repeat(20);
        expect(classifyAddressInput(`0x${hex40}`)).toEqual({ kind: 'address', clean: `0x${hex40.toLowerCase()}` });
        expect(classifyAddressInput(`  ${hex40}  `).kind).toBe('address');
    });

    it('accepts raw 64-hex public keys (restore/admission handles)', () => {
        const key = 'cd'.repeat(32);
        expect(classifyAddressInput(key)).toEqual({ kind: 'pubkey', clean: key });
        expect(classifyAddressInput(`0x${key}`).kind).toBe('pubkey');
    });

    it('rejects everything else', () => {
        expect(classifyAddressInput('').kind).toBe('invalid');
        expect(classifyAddressInput('0x1234').kind).toBe('invalid');
        expect(classifyAddressInput('not hex at all!').kind).toBe('invalid');
        expect(classifyAddressInput('zz'.repeat(20)).kind).toBe('invalid');
    });
});

describe('adding an arbiter by scan', () => {
    const a = `0x${'ab'.repeat(20)}`;
    const b = `0x${'cd'.repeat(20)}`;

    it('takes the address out of a pay code, and a bare address or key as it stands', () => {
        expect(arbiterFromScan(`edet://pay?a=${a}&c=chain`)).toBe(a);
        expect(arbiterFromScan(`  ${a.toUpperCase().replace('0X', '0x')} `)).toBe(a);
        expect(arbiterFromScan('ef'.repeat(32))).toBe('ef'.repeat(32));
    });

    it('refuses anything else, so a network code or an offer adds no line', () => {
        expect(arbiterFromScan('edet://buy?whatever')).toBeNull();
        expect(arbiterFromScan('not an address')).toBeNull();
        expect(arbiterFromScan('')).toBeNull();
    });

    it('appends one line, and not one the list already has', () => {
        expect(withArbiterLine('', a)).toBe(a);
        expect(withArbiterLine(`${a}\n`, b)).toBe(`${a}\n${b}`);
        expect(withArbiterLine(a, b)).toBe(`${a}\n${b}`);
        expect(withArbiterLine(`${a}\n${b}`, a)).toBe(`${a}\n${b}`);
        expect(withArbiterLine(`  ${a.toUpperCase().replace('0X', '0x')}`, a)).toBe(`  ${a.toUpperCase().replace('0X', '0x')}`);
    });
});
