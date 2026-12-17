import { describe, expect, it } from 'vitest';

import { PASSPHRASE_MIN, passphraseAction, passphraseTooShort } from '../passphrase';

describe('what the passphrase button does', () => {
    /** Mutation that bites: label by the field alone; the first case reads `remove`. */
    it('offers nothing over an empty field while no passphrase is set', () => {
        expect(passphraseAction(false, '')).toBe('none');
    });

    it('removes only a passphrase that is set', () => {
        expect(passphraseAction(true, '')).toBe('remove');
    });

    it('applies whatever was typed, to set one or to change it', () => {
        expect(passphraseAction(false, 'a long enough phrase')).toBe('apply');
        expect(passphraseAction(true, 'a long enough phrase')).toBe('apply');
    });
});

/**
 * **The vault takes no passphrase shorter than a backup file does.** Both are
 * guessed offline from a copy, at scrypt's pace. Mutation that bites: drop
 * the `passphraseTooShort` refusal in `BackupSecurity.svelte`'s
 * `applyPassphrase`, and `BackupSecurity.test.ts` sees a seven-character
 * passphrase applied.
 */
describe('the passphrase floor', () => {
    it('is the backup file’s: eight characters', () => {
        expect(PASSPHRASE_MIN).toBe(8);
        expect(passphraseTooShort('seven77')).toBe(true);
        expect(passphraseTooShort('eight888')).toBe(false);
    });

    it('does not call an empty field short: that removes a passphrase', () => {
        expect(passphraseTooShort('')).toBe(false);
    });
});
