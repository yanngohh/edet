/**
 * A network code fills the three fields a member otherwise types, and only
 * when it is read whole: a half-read declaration is one nobody chose.
 */
import { describe, expect, it } from 'vitest';
import { buildNetworkCode, parseNetworkCode } from '../networks';

const FP = 'ab'.repeat(32);

describe('network code', () => {
    it('round-trips chain id, every URL in order, and the fingerprint', () => {
        const nodes = ['http://192.168.1.141:7001', 'http://192.168.1.141:7002'];
        const code = buildNetworkCode('edet-lan', nodes, FP);
        expect(parseNetworkCode(code)).toEqual({ chainId: 'edet-lan', nodes, validatorSet: FP });
    });

    it('a code with no fingerprint declares none, and reads lowercase', () => {
        expect(parseNetworkCode(buildNetworkCode('c', ['https://a.example']))?.validatorSet).toBe('');
        expect(parseNetworkCode(buildNetworkCode('c', ['https://a.example'], FP.toUpperCase()))?.validatorSet).toBe(FP);
    });

    it('reads what the scanner hands over with stray whitespace', () => {
        expect(parseNetworkCode(`  ${buildNetworkCode('c', ['http://x:1'])}\n`)?.chainId).toBe('c');
    });

    it.each([
        ['another scheme', 'edet://pay?c=edet-lan&n=http://x:1'],
        ['a bare address', '0x' + '1'.repeat(40)],
        ['no chain id', 'edet://network?n=http://x:1'],
        ['no node', 'edet://network?c=edet-lan'],
        ['a URL that is not http(s)', 'edet://network?c=edet-lan&n=ftp://x:1'],
        ['one bad URL among good ones', 'edet://network?c=edet-lan&n=http://x:1&n=nonsense'],
        ['credentials in a URL', 'edet://network?c=edet-lan&n=http://u:p@x:1'],
        ['an unreadable fingerprint', 'edet://network?c=edet-lan&n=http://x:1&v=abc'],
        ['a chain id with a space', 'edet://network?c=edet%20lan&n=http://x:1'],
        ['more nodes than a network publishes', 'edet://network?c=c' + '&n=http://x:1'.repeat(9).replace(/:1/g, (_, i) => `:${i}`)],
    ])('refuses %s', (_name, text) => {
        expect(parseNetworkCode(text)).toBeNull();
    });
});
