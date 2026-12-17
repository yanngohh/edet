<script lang="ts">
  /**
   * Backup & security card (Settings): vault status, passphrase-encrypted
   * backup export/import, and the key-loss disclosure.
   */
  import { onDestroy } from 'svelte';
  import { _ } from 'svelte-i18n';
  import Fold from '../components/Fold.svelte';
  import Explain from '../components/Explain.svelte';
  import Button, { Label } from '@smui/button';
  import Textfield from '@smui/textfield';

  import {
    custodyDowngrade,
    custodyDowngradeAcknowledged,
    deviceKeyBackend,
    isLocked,
    isTauriAndroid,
    lockState,
    vaultMeta,
  } from '../common/vault';
  import { PASSPHRASE_MIN, passphraseAction, passphraseTooShort } from '../lib/passphrase';
  import { decodeBackup, importRefusal, suggestedBackupFileName, type BackupPayload } from '../common/backup';
  import { chooseActor, currentActorId, forgetKept, heldSecret, keptKeys, keyring, pendingIdentity } from '../lib/actors';
  import { nicknames, nicknamesByChain, setNickname } from '../lib/names';
  import { applyBackup, changeVaultPassphrase, exportBackupText, importPlan } from '../lib/guarded';
  import { copyText, memberName, shortAddress } from '../lib/display';
  import { formatDateTime } from '../common/functions';
  import { errorStore } from '../common/errorStore';
  import ReauthDialog from '../components/ReauthDialog.svelte';
  import { secureScreen } from '../lib/secureWindow';

  /**
   * **A backup is on screen while its fold is open**: a pasted backup's
   * ciphertext, and what is exported from it, so the window refuses
   * screenshots while it is (`lib/secureWindow.ts`).
   */
  let backupOpen = false;
  $: void secureScreen('backup', backupOpen);
  onDestroy(() => void secureScreen('backup', false));

  /**
   * **Every act on this card outlives the session**, so each asks for a fresh
   * proof immediately before it runs (`lib/reauth.ts`): the vault passphrase
   * where one is set, the screen lock on Android, a confirmation otherwise.
   * The act itself spends the proof (`lib/guarded.ts`), so a path that forgot
   * to ask cannot run it.
   */
  let reauth: ReauthDialog;

  /** The passphrase controls. Empty in both fields means "remove it". */
  let passOne = '';
  let passTwo = '';
  let passBusy = false;
  let hasPassphrase = false;
  void isLocked().then((v) => (hasPassphrase = v));
  $: passAction = passphraseAction(hasPassphrase, passOne);

  /**
   * Set, change or remove the vault passphrase.
   *
   * The secret ring is handed in and re-sealed under the new key in one call —
   * writing the lock record without re-sealing would lock the member out of
   * secrets the old key still encrypts.
   */
  async function applyPassphrase(): Promise<void> {
    if (passBusy || passAction === 'none') return;
    // The backup file's floor, for the same reason: both are guessed offline
    // from a copy (`lib/passphrase.ts::PASSPHRASE_MIN`).
    if (passphraseTooShort(passOne)) {
      errorStore.pushError($_('settings.backup.passTooShort', { default: 'Use a passphrase of at least 8 characters.' }));
      return;
    }
    if (passOne !== passTwo) {
      errorStore.pushError($_('settings.backup.vaultPassMismatch', { default: 'The two passphrases do not match.' }));
      return;
    }
    if (!(await reauth.ask('passphrase'))) return;
    passBusy = true;
    try {
      await changeVaultPassphrase($keyring, passOne === '' ? null : passOne);
      // Said once it is done: a change otherwise moved nothing on screen but
      // the "Last saved" time (walk 3 on the handset, 2026-10-06).
      errorStore.pushError(
        passOne === ''
          ? $_('settings.backup.passphraseRemoved', { default: 'Passphrase removed: this device alone opens the vault now.' })
          : hasPassphrase
            ? $_('settings.backup.passphraseChanged', { default: 'Passphrase changed: the old one no longer opens the vault.' })
            : $_('settings.backup.passphraseIsSet', { default: 'Passphrase set: this device asks for it whenever the vault opens.' }),
        'warning',
      );
      hasPassphrase = passOne !== '';
      passOne = '';
      passTwo = '';
    } catch (e) {
      errorStore.pushError(e instanceof Error ? e.message : String(e));
    } finally {
      passBusy = false;
    }
  }

  let exportPass = '';
  let exportPass2 = '';
  let exporting = false;
  let importText = '';
  let importPass = '';
  let importing = false;
  let fileInput: HTMLInputElement;

  /**
   * **One form at a time, Export or Import**: both at once read as one form
   * whose two halves did opposite things. Export is the default, and leaving
   * a form clears what was typed or pasted into it, so no passphrase or
   * backup text stays bound while it is out of sight.
   */
  let backupForm: 'export' | 'import' = 'export';
  function showForm(form: 'export' | 'import'): void {
    if (form === backupForm) return;
    if (backupForm === 'export') {
      exportPass = '';
      exportPass2 = '';
    } else {
      importText = '';
      importPass = '';
      conflict = null;
      if (fileInput) fileInput.value = '';
    }
    backupForm = form;
  }

  /**
   * **A file is offered only where a download is saved.** The Android
   * WebView has no download handler (wry registers no `DownloadListener`), so
   * a blob link clicked there saves nothing; the copy is the export there,
   * and "Backup file exported." is said only where a file was handed to a
   * download.
   */
  const canDownload = !isTauriAndroid();

  // The reserved 'pending' slot is an identity-in-waiting, not a member.
  $: identityCount = Object.keys($keyring).filter((k) => k !== 'pending').length;

  /**
   * **The keys the vault keeps besides the one this device acts with**
   * (`actors.ts::keptKeys`): a key a member slot was written over, kept under
   * its own name (`withSecret`), or another identity's. Each is listed by the
   * short form of its key and removed behind a fresh proof, since only its
   * recovery phrase brings it back. The acting identity's is not listed:
   * "Leave, change or lock" is its place.
   */
  $: kept = keptKeys($keyring, $currentActorId !== null ? heldSecret($currentActorId) : $pendingIdentity);

  async function removeKept(keyHex: string): Promise<void> {
    const key = shortAddress(keyHex) ?? keyHex;
    const what = $_('settings.backup.keptRemoveProof', {
      values: { key },
      default: `${key} is removed from this device. Only its recovery phrase brings it back.`,
    });
    if (!(await reauth.ask('forget', what))) return;
    forgetKept(keyHex);
  }

  function payload(): BackupPayload {
    return {
      schema_version: 2,
      seeds: $keyring,
      nicknames: $nicknames,
      nicknames_by_chain: $nicknamesByChain,
      actor: $currentActorId,
    };
  }

  function validExportPass(): boolean {
    if (exportPass.length < PASSPHRASE_MIN) {
      errorStore.pushError($_('settings.backup.passTooShort', { default: 'Use a passphrase of at least 8 characters.' }));
      return false;
    }
    if (exportPass !== exportPass2) {
      errorStore.pushError($_('settings.backup.passMismatch', { default: 'The passphrases do not match.' }));
      return false;
    }
    return true;
  }

  async function doExport(mode: 'download' | 'copy') {
    if (!validExportPass()) return;
    if (!(await reauth.ask('export'))) return;
    exporting = true;
    // Let the button state paint before the (CPU-bound) scrypt run.
    await new Promise((r) => setTimeout(r, 30));
    try {
      const text = exportBackupText(payload(), exportPass);
      if (mode === 'download' && canDownload) {
        const url = URL.createObjectURL(new Blob([text], { type: 'application/json' }));
        const a = document.createElement('a');
        a.href = url;
        a.download = suggestedBackupFileName();
        document.body.appendChild(a);
        a.click();
        a.remove();
        setTimeout(() => URL.revokeObjectURL(url), 5000);
        errorStore.pushError($_('settings.backup.exported', { default: 'Backup file exported.' }), 'warning');
      } else if (mode === 'download') {
        return;
      } else if (await copyText(text)) {
        errorStore.pushError($_('common.copied', { default: 'Copied to clipboard' }), 'warning');
      } else {
        // Nothing reached the clipboard: say so, and keep the passphrases so
        // a second try is one tap (and one confirmation) away.
        errorStore.pushError(
          canDownload
            ? $_('common.copyFailed', { default: 'Nothing was copied: this device refused the clipboard. Try again, or export the file instead.' })
            : $_('settings.backup.copyFailedNoFile', {
                default: 'Nothing was copied: this device refused the clipboard. Try again; this device saves no backup file, so the copy is the backup here.',
              }),
        );
        return;
      }
      exportPass = '';
      exportPass2 = '';
    } finally {
      exporting = false;
    }
  }

  function onPickFile() {
    const f = fileInput?.files?.[0];
    if (!f) return;
    void f.text().then((t) => (importText = t));
  }

  /**
   * A decoded backup that would REPLACE a secret this device holds, waiting
   * for the member to say which way: the held secret may be the only copy of
   * that identity, so a backup never overwrites one silently.
   */
  let conflict: { payload: BackupPayload; slots: string[] } | null = null;

  /** How a slot reads to the member: a name for an id, the waiting identity otherwise. */
  function slotName(slot: string): string {
    return slot === 'pending'
      ? $_('settings.backup.slotPending', { default: 'the identity waiting for its first trade' })
      : $memberName(Number(slot));
  }

  function finishImport(p: BackupPayload, replaceHeld: boolean): void {
    const imported = applyBackup($keyring, p, replaceHeld);
    if (p.nicknames_by_chain && typeof p.nicknames_by_chain === 'object') {
      // Filed per chain by the writer, so each chain's names go to that chain,
      // whatever this device reads now. Local names on this device win.
      nicknamesByChain.update((all) => {
        const next = { ...all };
        for (const [chain, names] of Object.entries(p.nicknames_by_chain ?? {})) {
          next[chain] = { ...names, ...(next[chain] ?? {}) };
        }
        return next;
      });
    } else {
      // An older backup names ids of the one chain it was written on, which
      // is read as the chain this device reads now.
      for (const [id, name] of Object.entries(p.nicknames ?? {})) {
        if (!$nicknames[Number(id)]) setNickname(Number(id), name);
      }
    }
    if ($currentActorId === null && p.actor !== null && p.actor !== undefined) {
      chooseActor(p.actor);
    }
    conflict = null;
    importText = '';
    importPass = '';
    if (fileInput) fileInput.value = '';
    errorStore.pushError(
      $_('settings.backup.imported', {
        values: { count: imported },
        default: `Backup restored — ${imported} identities imported into the vault.`,
      }),
      'warning',
    );
  }

  /** Replace the held secrets the backup names, behind a fresh proof. */
  async function replaceHeld(): Promise<void> {
    if (!conflict) return;
    const p = conflict.payload;
    if (!(await reauth.ask('import'))) return;
    finishImport(p, true);
  }

  async function doImport() {
    if (!importText.trim()) {
      errorStore.pushError($_('settings.backup.noFile', { default: 'Choose a backup file or paste its contents first.' }));
      return;
    }
    importing = true;
    conflict = null;
    await new Promise((r) => setTimeout(r, 30));
    try {
      const p = decodeBackup(importText, importPass);
      const plan = importPlan($keyring, p.seeds as unknown as Record<string, number[]>);
      if (plan.replace.length > 0) {
        conflict = { payload: p, slots: plan.replace };
        return;
      }
      finishImport(p, false);
    } catch (e) {
      switch (importRefusal(e)) {
        case 'wrong-passphrase':
          errorStore.pushError($_('settings.backup.wrongPass', { default: 'Wrong passphrase or corrupted backup.' }));
          break;
        case 'kdf-cost':
          errorStore.pushError(
            $_('settings.backup.kdfCost', {
              default:
                'This backup was written with key-derivation settings this wallet refuses: opening it would ask more memory or work of this device than it allows.',
            }),
          );
          break;
        case 'kdf-range':
          errorStore.pushError(
            $_('settings.backup.kdfRange', {
              default:
                'This backup was written with key-derivation settings this wallet refuses: they are missing or outside the range it accepts.',
            }),
          );
          break;
        case 'not-a-backup':
          errorStore.pushError($_('settings.backup.badFile', { default: 'This is not a valid edet backup file.' }));
          break;
        default:
          errorStore.pushError(String(e));
      }
    } finally {
      importing = false;
    }
  }
</script>

<div class="setting-item settings-section flex-column">
  <span class="setting-label">{$_('settings.backup.title', { default: 'Backup & security' })}</span>

  <div class="vault-status">
    <i class="material-icons" aria-hidden="true">enhanced_encryption</i>
    <div class="flex-column">
      <span>
        {$_('settings.backup.vaultStatus', {
          values: { count: identityCount },
          default: `Identity vault, encrypted at rest (XChaCha20-Poly1305, device-key wrapped). Keys in it: ${identityCount}.`,
        })}
      </span>
      {#if kept.length > 0}
        <span class="vault-sub">{$_('settings.backup.keptKeys', { default: 'Besides the key you act with, it keeps:' })}</span>
        <ul class="kept-keys">
          {#each kept as keyHex (keyHex)}
            <li class="kept-key">
              <span class="kept-key-hex" title={keyHex}>{shortAddress(keyHex)}</span>
              <Button variant="outlined" onclick={() => removeKept(keyHex)}>
                <Label>{$_('common.remove', { default: 'Remove' })}</Label>
              </Button>
            </li>
          {/each}
        </ul>
      {/if}
      {#if $deviceKeyBackend === 'keychain'}
        <span class="vault-sub">
          {$_('settings.backup.backendKeychain', {
            default: 'Device key held in the OS keychain — browser-storage dumps alone cannot open the vault.',
          })}
        </span>
      {:else if $deviceKeyBackend === 'keystore'}
        <span class="vault-sub">
          {$_('settings.backup.backendKeystore', {
            default: 'Device key wrapped by the hardware-backed Android Keystore — app-storage dumps alone cannot open the vault.',
          })}
        </span>
      {:else if $deviceKeyBackend === 'local'}
        <span class="vault-sub">
          {$_('settings.backup.backendLocal', {
            default: 'Device key in local app storage (wrapping only) — the desktop app uses the OS keychain; on Android the per-app sandbox isolates this storage.',
          })}
        </span>
      {/if}
      {#if $lockState !== 'none'}
        <span class="vault-sub">
          {$_('settings.backup.passphraseOn', {
            default: 'A passphrase is set: this device asks for it before it will open the vault or sign anything.',
          })}
        </span>
      {/if}
      {#if $vaultMeta && $vaultMeta.updated_at_ms > 0}
        <span class="vault-sub">
          {$_('settings.backup.lastSaved', {
            values: { time: formatDateTime($vaultMeta.updated_at_ms) },
            default: `Last saved: ${formatDateTime($vaultMeta.updated_at_ms)}`,
          })}
        </span>
      {/if}
    </div>
  </div>


  {#if $custodyDowngrade !== null && !$custodyDowngradeAcknowledged}
    <div class="custody-warning" role="alert">
      <i class="material-icons" aria-hidden="true">warning</i>
      <div class="flex-column">
        <span>
          {$_('settings.backup.downgrade', {
            default:
              'This device could not reach its secure key store, so the key that encrypts your signing keys is sitting in this app’s own storage beside them. Anything that can read the app’s data can open the vault.',
          })}
        </span>
        <span class="vault-sub">
          {$_('settings.backup.downgradeAdvice', {
            default:
              'Signing is blocked until you acknowledge this. A passphrase below then stands between that storage and your keys — and it can be guessed offline from a copy of it, so make it long; exporting a backup and restoring on a healthy device removes the problem.',
          })}
        </span>
        <div class="button-stack">
        <Button variant="raised" onclick={() => custodyDowngradeAcknowledged.set(true)}>
            <Label>{$_('settings.backup.downgradeAck', { default: 'I understand — sign anyway' })}</Label>
          </Button>
        </div>
      </div>
    </div>
  {/if}

  <Fold
    title={hasPassphrase
      ? $_('settings.backup.passphraseChange', { default: 'Change or remove the vault passphrase' })
      : $_('settings.backup.passphraseSet', { default: 'Set a vault passphrase' })}
    open={$custodyDowngrade !== null && !$custodyDowngradeAcknowledged}
  >
  <div class="setting-description">
    <Explain
      tone="plain"
      summary={$_('settings.backup.passphraseSummary', { default: 'A second factor beside this device.' })}
    >
      {$_('settings.backup.passphraseHelp', {
        default:
          "Your keys cannot be read without it, by anyone, this app included. It is never stored; a check derived from it together with this device's key is, so a copy of this app's storage tests no guess against it while that key stays in the device's key store — make it long all the same. It cannot be reset — your recovery phrase is the way back. Leave both fields empty to remove one.",
      })}
    </Explain>
  </div>
  <Textfield bind:value={passOne} type="password" label={$_('settings.backup.vaultPassphrase', { default: 'Vault passphrase (min 8 chars)' })} input$autocomplete="new-password" style="width: 100%" />
  <Textfield bind:value={passTwo} type="password" label={$_('settings.backup.vaultPassphraseAgain', { default: 'Repeat it' })} input$autocomplete="new-password" style="width: 100%" />
  <div class="button-stack">
  <Button variant="raised" disabled={passBusy || passAction === 'none'} onclick={applyPassphrase}>
      <Label>
        {passAction === 'remove'
          ? $_('settings.backup.passphraseRemove', { default: 'Remove the passphrase' })
          : $_('settings.backup.passphraseApply', { default: 'Apply' })}
      </Label>
    </Button>
  </div>
  </Fold>

  <Fold title={$_('settings.backup.fileTitle', { default: 'Backup file' })} bind:open={backupOpen}>
  <div class="setting-description">
      <Explain
        tone="plain"
        summary={$_('settings.backup.descriptionSummary', {
          default: 'A backup file carries the identities held on this device, encrypted with a passphrase you choose.',
        })}
      >
        {$_('settings.backup.description', {
          default:
            'It also carries your local names, and nothing else — the ledger itself lives on your community\'s nodes, and your recovery phrase is never included. Identities created from a phrase are restorable from the phrase alone; the backup matters for keys that have no phrase, like members you admitted or recovered here.',
        })}
      </Explain>
  </div>

  <div class="form-choice" role="group" aria-label={$_('settings.backup.fileTitle', { default: 'Backup file' })}>
    <Button
      variant={backupForm === 'export' ? 'raised' : 'outlined'}
      aria-pressed={backupForm === 'export'}
      onclick={() => showForm('export')}
    >
      <Label>{$_('settings.backup.exportTitle', { default: 'Export' })}</Label>
    </Button>
    <Button
      variant={backupForm === 'import' ? 'raised' : 'outlined'}
      aria-pressed={backupForm === 'import'}
      onclick={() => showForm('import')}
    >
      <Label>{$_('settings.backup.importTitle', { default: 'Import' })}</Label>
    </Button>
  </div>

  {#if backupForm === 'export'}
  <div class="row">
    <Textfield
      label={$_('settings.backup.passphrase', { default: 'Backup passphrase (min 8 chars)' })}
      type="password"
      bind:value={exportPass}
    />
    <Textfield
      label={$_('settings.backup.passphrase2', { default: 'Repeat passphrase' })}
      type="password"
      bind:value={exportPass2}
    />
  </div>
  <div class="button-stack">
    {#if canDownload}
      <Button variant="raised" disabled={exporting} onclick={() => doExport('download')}>
        <Label>{$_('settings.backup.exportNow', { default: 'Export backup file' })}</Label>
      </Button>
    {/if}
    <Button variant={canDownload ? 'outlined' : 'raised'} disabled={exporting} onclick={() => doExport('copy')}>
      <Label>{$_('settings.backup.exportCopy', { default: 'Copy backup to clipboard' })}</Label>
    </Button>
  </div>
  {:else}
  <div class="row">
    <input
      bind:this={fileInput}
      type="file"
      accept=".edet,application/json,text/plain"
      on:change={onPickFile}
      aria-label={$_('settings.backup.chooseFile', { default: 'Choose backup file' })}
    />
  </div>
  <Textfield
    textarea
    label={$_('settings.backup.pasteLabel', { default: '…or paste the backup contents' })}
    bind:value={importText}
    style="width: 100%;"
  />
  <div class="form-stack">
    <Textfield
      label={$_('settings.backup.importPass', { default: 'Passphrase' })}
      type="password"
      bind:value={importPass}
    />
    <div class="button-stack">
    <Button variant="raised" disabled={importing || conflict !== null} onclick={doImport}>
      <Label>{$_('settings.backup.importNow', { default: 'Restore backup' })}</Label>
    </Button>
    </div>
    {#if conflict}
      <div class="import-conflict" role="alert">
        <span>
          {$_('settings.backup.importConflict', {
            values: { names: conflict.slots.map(slotName).join(', ') },
            default: `This backup holds a different key for ${conflict.slots.map(slotName).join(', ')} than this device does. Replacing it drops the key this device holds, which may be the only copy of that identity.`,
          })}
        </span>
        <div class="button-stack">
          <Button variant="outlined" onclick={() => conflict && finishImport(conflict.payload, false)}>
            <Label>{$_('settings.backup.importKeep', { default: "Keep this device's keys" })}</Label>
          </Button>
          <Button variant="raised" onclick={replaceHeld}>
            <Label>{$_('settings.backup.importReplace', { default: 'Replace them' })}</Label>
          </Button>
        </div>
      </div>
    {/if}
  </div>
  {/if}
  </Fold>

  <!-- Key-loss / key-compromise disclosure: the in-app home of the
       protocol's key-custody boundary, kept next to the backup tools. -->
  <Fold title={$_('settings.backup.keyLossTitle', { default: 'If your key is lost or stolen' })}>
  <div class="key-disclosure-item">
      <Explain
        tone="plain"
        summary={$_('settings.backup.keyLossSummary', {
          default: 'Lost: your recovery phrase re-derives your key on any device.',
        })}
      >
        {$_('settings.backup.keyLossBody', {
          default:
            'That is the primary path back. Without the phrase (and without a backup of this vault), the key is gone; if you nominated guardians in advance, enough of them together can move your account to a new key after the veto window, keeping your standing and history. Without guardians, the only way back is to start again with a new key: your old standing stays with the lost key, and its open debts default on their due dates, falling on whoever stood behind them.',
        })}
      </Explain>
  </div>
  <div class="key-disclosure-item">
      <Explain
        tone="plain"
        summary={$_('settings.backup.keyTheftSummary', {
          default: 'Stolen: there is no freeze — whoever holds the key or phrase IS this identity.',
        })}
      >
        {$_('settings.backup.keyTheftBody', {
          default:
            'Act immediately: have your guardians request a rotation to a new key of yours (your old key would veto a thief\'s rotation — a thief\'s key can\'t stop your guardians), and warn your trading partners. Treat the phrase and backup files as equivalent to the key: guard all of them.',
        })}
      </Explain>
  </div>
  </Fold>
</div>

<ReauthDialog bind:this={reauth} />

<style>
  .form-choice {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
    margin-bottom: 12px;
  }
  .import-conflict {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 12px;
    border-radius: 8px;
    border: 1px solid var(--mdc-theme-error, #d32f2f);
    font-size: 0.9rem;
    line-height: 1.45;
  }
  .custody-warning {
    display: flex;
    gap: 10px;
    align-items: flex-start;
    padding: 12px;
    border-radius: 8px;
    border: 1px solid var(--mdc-theme-error, #d32f2f);
    color: var(--mdc-theme-error, #d32f2f);
  }

  .setting-item {
    margin: 0;
  }
  .setting-label {
    font-weight: 600;
    margin-bottom: 8px;
    color: var(--mdc-theme-primary);
    font-size: 1.1rem;
  }
  .setting-description {
    margin: 4px 0 12px 0;
    color: var(--mdc-theme-text-secondary-on-surface);
    line-height: 1.5;
    font-size: 0.95rem;
  }
  .vault-status {
    display: flex;
    gap: 10px;
    align-items: flex-start;
    padding: 10px 14px;
    border-radius: 8px;
    border: 1px solid rgba(46, 125, 50, 0.4);
    background: rgba(46, 125, 50, 0.06);
    margin-bottom: 10px;
    font-size: 0.9rem;
    line-height: 1.45;
  }
  :global(.dark-theme) .vault-status {
    background: rgba(46, 125, 50, 0.12);
    border-color: rgba(46, 125, 50, 0.3);
  }
  .vault-status i {
    color: #2e7d32;
  }
  :global(.dark-theme) .vault-status i {
    color: #a5d6a7;
  }
  .vault-sub {
    color: var(--mdc-theme-text-secondary-on-surface, #666);
    font-size: 0.82rem;
  }
  .kept-keys {
    list-style: none;
    margin: 4px 0 6px;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .kept-key {
    display: flex;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
  }
  .kept-key-hex {
    font-family: monospace;
  }
  .row {
    display: flex;
    gap: 12px;
    align-items: flex-end;
    flex-wrap: wrap;
    margin-bottom: 8px;
  }
  /* The two passphrase fields share a wide row and stack on a phone, each at
     the row's full width: at MDC's own 220 px a label such as "Backup
     passphrase (min 8 chars)" was cut off on a handset. */
  .row :global(.mdc-text-field) {
    flex: 1 1 260px;
    min-width: 0;
  }
  input[type='file'] {
    font: inherit;
    color: var(--mdc-theme-on-surface);
  }
  .key-disclosure-item {
    margin: 10px 0 0 0;
    font-size: 0.9rem;
    line-height: 1.5;
    color: var(--mdc-theme-text-secondary-on-surface);
  }
  .flex-column {
    display: flex;
    flex-direction: column;
  }
</style>
