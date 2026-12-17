import { describe, expect, it, vi } from 'vitest';
import { budgeted, isBudgetRefusal, optional } from '../budget';

const noWait = async () => {};

describe('a read under the node’s budget', () => {
    it('knows the 429 the api throws from every other failure', () => {
        expect(isBudgetRefusal(new Error('/params: 429'))).toBe(true);
        expect(isBudgetRefusal(new Error('/params: 404'))).toBe(false);
        expect(isBudgetRefusal(new TypeError('Failed to fetch'))).toBe(false);
    });

    it('is tried once more after the bucket refills, and only then', async () => {
        const read = vi.fn<() => Promise<string>>().mockRejectedValueOnce(new Error('/members: 429')).mockResolvedValueOnce('members');
        const sleep = vi.fn(noWait);
        await expect(budgeted(read, 400, sleep)).resolves.toBe('members');
        expect(read).toHaveBeenCalledTimes(2);
        expect(sleep).toHaveBeenCalledWith(400);
        const twice = vi.fn<() => Promise<string>>().mockRejectedValue(new Error('/members: 429'));
        await expect(budgeted(twice, 400, noWait)).rejects.toThrow('/members: 429');
        expect(twice).toHaveBeenCalledTimes(2);
    });

    it('does not retry a failure that is not the budget', async () => {
        const read = vi.fn<() => Promise<string>>().mockRejectedValue(new Error('/members: 500'));
        await expect(budgeted(read, 400, noWait)).rejects.toThrow('/members: 500');
        expect(read).toHaveBeenCalledTimes(1);
    });

    it('an optional read answers undefined when it fails, so the last answer stands', async () => {
        const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
        await expect(optional(async () => 'params', 400, noWait)).resolves.toBe('params');
        await expect(optional(async () => { throw new Error('/params: 429'); }, 400, noWait)).resolves.toBeUndefined();
        expect(warn).toHaveBeenCalledTimes(1);
        warn.mockRestore();
    });
});
