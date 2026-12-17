import { describe, expect, it } from 'vitest';

import {
    BACKUP_MAGIC,
    BackupDecryptError,
    BackupFormatError,
    BackupKdfError,
    decodeBackup,
    encodeBackup,
    importRefusal,
    parseEnvelope,
    suggestedBackupFileName,
    type BackupPayload,
} from '../backup';

// Light KDF for tests — production uses DEFAULT_KDF (N=2^15).
const KDF = { N: 2 ** 8, r: 8, p: 1 };

const payload: BackupPayload = {
    schema_version: 2,
    seeds: { 5: Array(32).fill(42), 7: Array(32).fill(9) },
    nicknames: { 5: 'Ada' },
    actor: 5,
};

describe('backup envelope', () => {
    it('round-trips through encrypt/decrypt', () => {
        const text = encodeBackup(payload, 'correct horse battery', KDF);
        const back = decodeBackup(text, 'correct horse battery');
        expect(back).toEqual(payload);
    });

    it('rejects a wrong passphrase via AEAD, not silently', () => {
        const text = encodeBackup(payload, 'right-pass', KDF);
        expect(() => decodeBackup(text, 'wrong-pass')).toThrow(BackupDecryptError);
    });

    it('never contains secret material in the plaintext envelope', () => {
        const text = encodeBackup(payload, 'right-pass', KDF);
        // The secrets as JSON would appear as long runs of "42," — assert the
        // serialized plaintext payload is not embedded anywhere.
        expect(text).not.toContain(JSON.stringify(payload.seeds));
        expect(text).not.toContain('"Ada"');
        const env = parseEnvelope(text);
        expect(env.magic).toBe(BACKUP_MAGIC);
        expect(env.kdf.algo).toBe('scrypt');
    });

    it('rejects garbage, foreign files, and memory-bomb KDF params', () => {
        expect(() => parseEnvelope('not json')).toThrow(BackupFormatError);
        expect(() => parseEnvelope(JSON.stringify({ magic: 'OTHER' }))).toThrow(BackupFormatError);
        const text = encodeBackup(payload, 'p'.repeat(8), KDF);
        const env = JSON.parse(text);
        env.kdf.N = 2 ** 30;
        expect(() => parseEnvelope(JSON.stringify(env))).toThrow(BackupFormatError);
    });

    it('names the scrypt memory and parallelism bounds before any key is derived', () => {
        const text = encodeBackup(payload, 'p'.repeat(8), KDF);
        const withKdf = (kdf: Partial<{ N: number; r: number; p: number }>) => {
            const env = JSON.parse(text);
            Object.assign(env.kdf, kdf);
            return JSON.stringify(env);
        };
        // 128 * N * r over 256 MiB: each value inside its own range, the product out.
        const over = [
            { N: 2 ** 22, r: 8 },
            { N: 2 ** 20, r: 32 },
            { N: 2 ** 21, r: 2 },
        ];
        for (const kdf of over) {
            expect(() => parseEnvelope(withKdf(kdf))).toThrow(/memory/);
            expect(() => decodeBackup(withKdf(kdf), 'p'.repeat(8))).toThrow(BackupFormatError);
        }
        expect(() => parseEnvelope(withKdf({ p: 5 }))).toThrow(/parallelism/);
        // exactly 256 MiB, and the default, are kept
        expect(() => parseEnvelope(withKdf({ N: 2 ** 21, r: 1 }))).not.toThrow();
        expect(() => parseEnvelope(withKdf({ N: 2 ** 15, r: 8, p: 4 }))).not.toThrow();
    });

    /**
     * **A backup whose key-derivation settings are refused says so**, and
     * names which way: a setting over this device's bounds is a cost, one
     * missing or below what scrypt takes is out of range. A file that is no
     * backup at all still reads as one, and a wrong passphrase as one.
     *
     * Mutation that bites: throw a plain `BackupFormatError` for a refused
     * setting; the page calls a real backup foreign.
     */
    it('tells a refused key-derivation setting from a file that is no backup', () => {
        const text = encodeBackup(payload, 'p'.repeat(8), KDF);
        const withKdf = (kdf: Record<string, unknown>) => {
            const env = JSON.parse(text);
            Object.assign(env.kdf, kdf);
            return JSON.stringify(env);
        };
        const refusalOf = (file: string, pass = 'p'.repeat(8)) => {
            try {
                decodeBackup(file, pass);
            } catch (e) {
                return importRefusal(e);
            }
            return 'restored';
        };
        for (const kdf of [{ N: 2 ** 22, r: 8 }, { N: 2 ** 30 }, { r: 64 }, { p: 5 }]) {
            expect(() => parseEnvelope(withKdf(kdf))).toThrow(BackupKdfError);
            expect(refusalOf(withKdf(kdf))).toBe('kdf-cost');
        }
        for (const kdf of [{ N: 1 }, { r: 0 }, { p: 0 }, { N: 'many' }, { p: undefined }]) {
            expect(refusalOf(withKdf(kdf))).toBe('kdf-range');
        }
        for (const garbage of ['not json', JSON.stringify({ magic: 'OTHER' }), text.replace('"scrypt"', '"argon2id"')]) {
            expect(refusalOf(garbage)).toBe('not-a-backup');
        }
        expect(refusalOf(text, 'wrong-pass')).toBe('wrong-passphrase');
        expect(refusalOf(text)).toBe('restored');
        expect(importRefusal(new Error('elsewhere'))).toBeNull();
    });

    it('refuses an empty passphrase', () => {
        expect(() => encodeBackup(payload, '', KDF)).toThrow(BackupFormatError);
    });

    it('suggests a dated .edet filename', () => {
        expect(suggestedBackupFileName(new Date('2026-07-24T12:00:00Z'))).toBe('edet-backup-2026-07-24.edet');
    });
});
