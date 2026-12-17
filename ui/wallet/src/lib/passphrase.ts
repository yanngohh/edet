/**
 * What the passphrase button does, from what the vault holds and what the
 * member typed.
 *
 * The label used to follow the field alone, so a vault with NO passphrase read
 * "Remove the passphrase" over an empty field, offering to remove something
 * that was not there. Removing is an act only a set passphrase has; with none
 * set, an empty field asks for nothing at all.
 */
export type PassphraseAction = 'apply' | 'remove' | 'none';

export function passphraseAction(hasPassphrase: boolean, typed: string): PassphraseAction {
    if (typed !== '') return 'apply';
    return hasPassphrase ? 'remove' : 'none';
}

/**
 * **The shortest passphrase this device takes**, for the vault as for a backup
 * file (`BackupSecurity.svelte`). A backup file is guessed OFFLINE from a
 * copy, and so is the vault wherever its device key sits beside it (the
 * custody fallback, `common/vault.ts`), at about a tenth of a second a guess
 * on a phone and far less on a desktop, so a short one is not a second
 * factor, it is a delay. Counted as the backup's has always been, in UTF-16
 * units.
 */
export const PASSPHRASE_MIN = 8;

/** Is `typed` long enough to set? An empty field is not a passphrase at all
 *  (`passphraseAction` reads it as removing one), so it is not "too short". */
export function passphraseTooShort(typed: string): boolean {
    return typed !== '' && typed.length < PASSPHRASE_MIN;
}
