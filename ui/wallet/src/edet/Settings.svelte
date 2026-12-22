<script lang="ts">
  import { _ } from 'svelte-i18n';
  import Explain from '../components/Explain.svelte';
  import List, { Item, Graphic, Text } from '@smui/list';
  import Button, { Label } from '@smui/button';
  import Textfield from '@smui/textfield';

  import { localizationSettings, updateSetting, TIMEZONE_OPTIONS, LOCALE_OPTIONS } from '../common/localizationSettings';
  import { formatDateTime, formatNumber } from '../common/functions';
  import { lsGet, lsSet } from '../common/safeStorage';
  import { currentActorId } from '../lib/actors';
  import { nicknames, setNickname } from '../lib/names';
  import { addressOf, copyText } from '../lib/display';
  import { activeBase, customChainId, customNodeUrl, customValidatorSet, myMember, networkId, networkView, nodeUrlLocked, proposalsView } from '../lib/node';
  import { hasNoStanding } from '../lib/allowance';
  import { proposedAsValidator, validatorKeyPlace } from '../lib/home';
  import { NETWORKS } from '../lib/networks';
  import { SECTION, sectionRequest } from '../lib/nav';
  import { errorStore } from '../common/errorStore';
  import MemberChip from '../components/MemberChip.svelte';
  import AccountRecovery from './AccountRecovery.svelte';
  import BackupSecurity from './BackupSecurity.svelte';
  import AccountActions from './AccountActions.svelte';
  import NodeHostSettings from './NodeHostSettings.svelte';
  import NetworkCodeScan from '../components/NetworkCodeScan.svelte';
  import ReauthDialog from '../components/ReauthDialog.svelte';
  import {
    applyNetworkDraft,
    chainMove,
    currentDraft,
    draftChanges,
    draftNeedsProof,
    fillFromCode,
    setMove,
    type NetworkDraft,
  } from '../lib/networkDraft';
  import ValidatorKeyCard from './wallet/ValidatorKeyCard.svelte';

  let theme: 'light' | 'dark' | 'system' = (lsGet('edet-theme') as any) || 'system';

  function updateTheme(newTheme: string) {
    theme = newTheme as any;
    lsSet('edet-theme', theme);
    const darkState = theme === 'dark' || (theme === 'system' && window.matchMedia('(prefers-color-scheme: dark)').matches);
    const themeLink = document.getElementById('smui-theme') as HTMLLinkElement;
    if (themeLink) {
      themeLink.href = darkState ? '/smui-dark.css' : '/smui.css';
    }
    if (darkState) {
        document.documentElement.classList.add('dark-theme');
    } else {
        document.documentElement.classList.remove('dark-theme');
    }
  }

  $: theme, updateTheme(theme);

  // Preview values
  const sampleTimestamp = Date.now();
  const sampleNumber = 1234.56;

  $: dateTimePreview = $localizationSettings && formatDateTime(sampleTimestamp);
  $: numberPreview = $localizationSettings && formatNumber(sampleNumber, 2);

  // **Registering a consensus key, for a member it does not yet concern**: one
  // whose standing can pay for the write may be asked to run a validator, and
  // the key comes before any proposal can name them. A validator, a member a
  // proposal would seat, and one with a key registered find the full card on
  // their wallet instead (`lib/home.ts::validatorKeyPlace`).
  $: keyPlace = $myMember
    ? validatorKeyPlace({
        isValidator: $myMember.is_validator,
        proposed: proposedAsValidator($proposalsView?.proposals, $myMember.id),
        registeredKey: $myMember.consensus_key,
        hasStanding: !hasNoStanding($myMember, $networkView?.dust ?? 0.01),
      })
    : null;

  // Identity
  let nicknameDraft = '';
  $: if ($currentActorId !== null && nicknameDraft === '') {
    nicknameDraft = $nicknames[$currentActorId] ?? '';
  }

  function saveNickname() {
    if ($currentActorId === null) return;
    setNickname($currentActorId, nicknameDraft);
  }

  async function copyMyAddress() {
    const addr = $currentActorId === null ? null : $addressOf($currentActorId);
    if (addr && (await copyText(addr))) {
      errorStore.pushError($_('common.copied', { default: 'Copied to clipboard' }), 'warning');
    }
  }

  /**
   * **The network declaration, edited as a draft and written on Apply**
   * (`lib/networkDraft.ts`): a field bound to the declaration's stores, or a
   * network code scanned into them, re-pointed every read, mark and
   * submission the moment it changed. A change of chain is said on its own
   * first, since it moves what every signature binds to, and the write is
   * behind a fresh proof wherever this device holds an identity.
   */
  let draft: NetworkDraft = currentDraft();
  let reauth: ReauthDialog;
  let confirmChain = false;
  // A declaration written elsewhere meanwhile (a pay code's fingerprint the
  // member accepted, `AnchorOffer`) is followed by a draft nobody has touched,
  // so Apply never writes the old one back over it.
  let inForce: NetworkDraft = currentDraft();
  $: followInForce({ id: $networkId, nodes: $customNodeUrl, chainId: $customChainId, validatorSet: $customValidatorSet });
  function followInForce(now: NetworkDraft): void {
    const untouched =
      draft.id === inForce.id && draft.nodes === inForce.nodes && draft.chainId === inForce.chainId && draft.validatorSet === inForce.validatorSet;
    if (untouched) draft = { ...now };
    inForce = { ...now };
  }
  $: pending = draft && draftChanges(draft);
  $: move = draft && chainMove(draft);
  // The chain kept and the validators changed: said as a chain move is.
  $: validators = draft && setMove(draft);
  $: if (!pending) confirmChain = false;

  async function applyNetwork(): Promise<void> {
    if (!draftChanges(draft)) return;
    const { from, to } = chainMove(draft);
    if ((from !== to || setMove(draft)) && !confirmChain) {
      confirmChain = true;
      return;
    }
    if (draftNeedsProof(draft) && !(await reauth.ask('network'))) return;
    applyNetworkDraft(draft);
    confirmChain = false;
    draft = currentDraft();
  }

  function discardNetwork(): void {
    draft = currentDraft();
    confirmChain = false;
  }
</script>

<div class="settings-container flex-column">
  <div class="settings-card">
    <h2 class="section-title">{$_('settings.title', { default: 'Settings' })}</h2>

    <!-- Guardians: a to-do, so it leads until it is done -->
    {#if !$myMember?.guardian}
      <AccountRecovery />
    {/if}

    <!-- Language -->
    <div class="setting-item settings-section flex-column">
      <span class="setting-label">{$_('settings.language', { default: 'Language' })}</span>
      <select bind:value={$localizationSettings.locale} class="timezone-select">
        {#each LOCALE_OPTIONS as lang}
          <option value={lang.value}>{lang.label}</option>
        {/each}
      </select>
    </div>

    <!-- Theme Setting -->
    <div class="setting-item settings-section flex-column">
      <span class="setting-label">{$_('settings.theme', { default: 'Theme' })}</span>

      <List class="theme-list">
        <Item onclick={() => (theme = 'light')} selected={theme === 'light'}>
          <Graphic class="material-icons">{theme === 'light' ? 'radio_button_checked' : 'radio_button_unchecked'}</Graphic>
          <Text>{$_('settings.themeLight', { default: 'Light' })}</Text>
        </Item>
        <Item onclick={() => (theme = 'dark')} selected={theme === 'dark'}>
          <Graphic class="material-icons">{theme === 'dark' ? 'radio_button_checked' : 'radio_button_unchecked'}</Graphic>
          <Text>{$_('settings.themeDark', { default: 'Dark' })}</Text>
        </Item>
        <Item onclick={() => (theme = 'system')} selected={theme === 'system'}>
          <Graphic class="material-icons">{theme === 'system' ? 'radio_button_checked' : 'radio_button_unchecked'}</Graphic>
          <Text>{$_('settings.themeSystem', { default: 'System' })}</Text>
        </Item>
      </List>
    </div>

    <!-- Date & Time Format -->
    <div class="setting-item settings-section flex-column">
      <span class="setting-label">{$_('settings.dateTimeFormat', { default: 'Date & time format' })}</span>

      <div class="subsetting">
        <span class="subsetting-label">{$_('settings.dateFormat', { default: 'Date format' })}</span>
        <List class="format-list">
          <Item onclick={() => updateSetting('dateFormat', 'iso')} selected={$localizationSettings.dateFormat === 'iso'}>
            <Graphic class="material-icons">{$localizationSettings.dateFormat === 'iso' ? 'radio_button_checked' : 'radio_button_unchecked'}</Graphic>
            <Text>{$_('settings.dateFormatISO', { default: 'ISO 8601 (YYYY-MM-DD)' })}</Text>
          </Item>
          <Item onclick={() => updateSetting('dateFormat', 'us')} selected={$localizationSettings.dateFormat === 'us'}>
            <Graphic class="material-icons">{$localizationSettings.dateFormat === 'us' ? 'radio_button_checked' : 'radio_button_unchecked'}</Graphic>
            <Text>{$_('settings.dateFormatUS', { default: 'US Format (MM/DD/YYYY)' })}</Text>
          </Item>
          <Item onclick={() => updateSetting('dateFormat', 'eu')} selected={$localizationSettings.dateFormat === 'eu'}>
            <Graphic class="material-icons">{$localizationSettings.dateFormat === 'eu' ? 'radio_button_checked' : 'radio_button_unchecked'}</Graphic>
            <Text>{$_('settings.dateFormatEU', { default: 'European Format (DD/MM/YYYY)' })}</Text>
          </Item>
        </List>
      </div>

      <div class="subsetting">
        <span class="subsetting-label">{$_('settings.timeFormat', { default: 'Time format' })}</span>
        <List class="format-list">
          <Item onclick={() => updateSetting('timeFormat', '24h')} selected={$localizationSettings.timeFormat === '24h'}>
            <Graphic class="material-icons">{$localizationSettings.timeFormat === '24h' ? 'radio_button_checked' : 'radio_button_unchecked'}</Graphic>
            <Text>{$_('settings.timeFormat24h', { default: '24-hour' })}</Text>
          </Item>
          <Item onclick={() => updateSetting('timeFormat', '12h')} selected={$localizationSettings.timeFormat === '12h'}>
            <Graphic class="material-icons">{$localizationSettings.timeFormat === '12h' ? 'radio_button_checked' : 'radio_button_unchecked'}</Graphic>
            <Text>{$_('settings.timeFormat12h', { default: '12-hour' })}</Text>
          </Item>
        </List>
      </div>

      <div class="preview">
        <span class="preview-label">{$_('settings.preview', { default: 'Preview' })}:</span>
        <span class="preview-value">{dateTimePreview}</span>
      </div>
    </div>

    <!-- Timezone -->
    <div class="setting-item settings-section flex-column">
      <span class="setting-label">{$_('settings.timezone', { default: 'Timezone' })}</span>
      <select bind:value={$localizationSettings.timezone} class="timezone-select">
        {#each TIMEZONE_OPTIONS as tz}
          <option value={tz.value} disabled={tz.disabled}>{tz.label}</option>
        {/each}
      </select>
    </div>

    <!-- Number Format -->
    <div class="setting-item settings-section flex-column">
      <span class="setting-label">{$_('settings.numberFormat', { default: 'Number format' })}</span>

      <List class="format-list">
        <Item onclick={() => updateSetting('numberFormat', 'dot-comma')} selected={$localizationSettings.numberFormat === 'dot-comma'}>
          <Graphic class="material-icons">{$localizationSettings.numberFormat === 'dot-comma' ? 'radio_button_checked' : 'radio_button_unchecked'}</Graphic>
          <Text>{$_('settings.numberFormatDotComma', { default: 'Dot decimal, comma thousands' })}</Text>
        </Item>
        <Item onclick={() => updateSetting('numberFormat', 'comma-dot')} selected={$localizationSettings.numberFormat === 'comma-dot'}>
          <Graphic class="material-icons">{$localizationSettings.numberFormat === 'comma-dot' ? 'radio_button_checked' : 'radio_button_unchecked'}</Graphic>
          <Text>{$_('settings.numberFormatCommaDot', { default: 'Comma decimal, dot thousands' })}</Text>
        </Item>
      </List>

      <div class="preview">
        <span class="preview-label">{$_('settings.preview', { default: 'Preview' })}:</span>
        <span class="preview-value">{numberPreview}</span>
      </div>
    </div>

    <!-- Identity -->
    <div class="setting-item settings-section flex-column">
      <span class="setting-label">{$_('settings.identity.title', { default: 'Identity' })}</span>
      {#if $currentActorId !== null}
        <div class="identity-row">
          <MemberChip memberId={$currentActorId} size={36} detail={$_('settings.identity.actingAs', { default: 'acting on this device' })} />
        </div>
        {#if $addressOf($currentActorId)}
          <div class="identity-address">
            <code>{$addressOf($currentActorId)}</code>
            <button
              type="button"
              class="copy-btn"
              aria-label={$_('common.copy', { default: 'Copy' })}
              title={$_('common.copy', { default: 'Copy' })}
              on:click={copyMyAddress}
            >
              <i class="material-icons" aria-hidden="true">content_copy</i>
            </button>
          </div>
        {/if}
        <div class="form-stack">
          <Textfield
            label={$_('settings.identity.nickname', { default: 'Display name (local only)' })}
            bind:value={nicknameDraft}
          />
          <div class="button-stack">
          <Button variant="outlined" onclick={saveNickname}>
            <Label>{$_('common.save', { default: 'Save' })}</Label>
          </Button>
          </div>
        </div>
        <p class="setting-description">
          {$_('settings.identity.nicknameNote', {
            default: 'Names never leave this device — on the ledger you are your account, not a username.',
          })}
        </p>
        <div class="setting-description">
            <Explain
              tone="plain"
              summary={$_('settings.identity.phraseSummary', {
                default: 'Your identity key derives from your recovery phrase.',
              })}
            >
              {$_('settings.identity.phraseNote', {
                default:
                  'The phrase is never stored anywhere — whoever holds it can become you, and without it a lost device cannot be recovered (unless your guardians rotate you to a new key). Keep it written down, offline.',
              })}
            </Explain>
        </div>
      {/if}
    </div>

    <!-- Backup & security -->
    <BackupSecurity />

    <!-- Guardians, once nominated: out of the way -->
    {#if $myMember?.guardian}
      <AccountRecovery />
    {/if}

    {#if keyPlace === 'settings' && $myMember}
      <div class="setting-item flex-column">
        <ValidatorKeyCard member={$myMember.id} isValidator={false} proposed={false} registeredKey={null} />
      </div>
    {/if}

    <!-- Connection -->
    <div class="setting-item settings-section flex-column">
      <span class="setting-label">{$_('settings.connection.title', { default: 'Node connection' })}</span>
      {#if nodeUrlLocked}
        <p class="setting-description">
          {$_('settings.connection.locked', {
            default: 'This instance is bound to its node by the launcher — one device, one node, one identity.',
          })}
        </p>
        <code class="node-url">{$activeBase}</code>
      {:else}
        <div class="setting-description">
          <Explain
            tone="plain"
            summary={$_('settings.connection.networkSummary', { default: 'The network this device acts in.' })}
          >
            {$_('settings.connection.network', {
              default:
                'Your standing lives on one ledger, and there is no way to carry it to another — so change this only deliberately.',
            })}
          </Explain>
        </div>
        <List class="network-list">
          {#each NETWORKS as n (n.id)}
            <Item onclick={() => (draft = { ...draft, id: n.id })} selected={draft.id === n.id}>
              <Graphic class="material-icons">
                {draft.id === n.id ? 'radio_button_checked' : 'radio_button_unchecked'}
              </Graphic>
              <Text>{$_(`settings.connection.net.${n.id}`, { default: n.id })}</Text>
            </Item>
          {/each}
        </List>
        {#if draft.id === 'custom'}
          <NetworkCodeScan action="apply" bind:nodes={draft.nodes} on:scanned={(e) => (draft = fillFromCode(draft, e.detail))} />
          <Textfield
            label={$_('settings.connection.chain', { default: 'Chain id' })}
            bind:value={draft.chainId}
            style="width: 100%;"
          />
          <div class="setting-description">
              <Explain
                tone="plain"
                summary={$_('settings.connection.chainSummary', {
                  default: 'The chain id is what every signature from this device binds to.',
                })}
              >
                <!-- Its own key: `chainHelp` is also the onboarding step's
                     copy, where the whole sentence belongs — a first-run
                     screen is the one place not to fold an explanation. -->
                {$_('settings.connection.chainDetail', {
                  default:
                    'Take it from whoever runs the network — it is in the genesis file, and every node shows it under Network — never from the node you are about to trust: a node that names the chain chooses which ledger you sign for.',
                })}
              </Explain>
          </div>
          <Textfield
            label={$_('settings.connection.validatorSet', { default: 'Validator set fingerprint' })}
            bind:value={draft.validatorSet}
            style="width: 100%;"
          />
          <div class="setting-description">
            <Explain
              tone="plain"
              summary={$_('settings.connection.validatorSetSummary', {
                default: 'Which validators your app counts signatures from.',
              })}
            >
              {$_('settings.connection.validatorSetHelp', {
                default:
                  'From whoever runs the network, beside the chain id — or carried by a member\'s pay code. Your app believes a figure only when validators holding more than a third of the voting power signed it, and this says which validators those are. A node never chooses it.',
              })}
            </Explain>
          </div>
        {/if}
        {#if pending}
          <div class="network-apply" role="status">
            {#if confirmChain && move && move.from !== move.to}
              <p class="network-chain-move" role="alert">
                {$_('settings.connection.chainMove', {
                  values: { from: move.from ?? '—', to: move.to ?? '—' },
                  default: `Your signatures will bind to the chain ${move.to ?? '—'} instead of ${move.from ?? '—'}. What you have built on ${move.from ?? '—'} stays there and does not come with you.`,
                })}
              </p>
            {:else if confirmChain && validators}
              <p class="network-chain-move" role="alert">
                {$_('settings.connection.setMove', {
                  values: { chain: validators.chain, from: validators.from, to: validators.to },
                  default: `The chain stays ${validators.chain}, but these are not the validators this device follows for it: the code names the validator set ${validators.to}, and this device follows ${validators.from}. What you sign under them is valid wherever the chain ${validators.chain} runs, on the ledger these validators keep as on the one you follow now. Apply it only if whoever runs your network gave it to you.`,
                })}
              </p>
            {:else}
              <p class="network-pending">
                {$_('settings.connection.pending', {
                  default: 'Nothing has changed yet: this device still reads and submits where it did until you apply.',
                })}
              </p>
            {/if}
            <div class="button-stack">
              <Button variant="outlined" onclick={discardNetwork}>
                <Label>{$_('settings.connection.discard', { default: 'Discard' })}</Label>
              </Button>
              <Button variant="raised" onclick={applyNetwork}>
                <Label>
                  {confirmChain && move && move.from !== move.to
                    ? $_('settings.connection.changeChain', { default: 'Change the chain' })
                    : confirmChain && validators
                      ? $_('settings.connection.changeSet', { default: 'Follow these validators' })
                      : $_('settings.connection.apply', { default: 'Apply' })}
                </Label>
              </Button>
            </div>
          </div>
        {/if}
      {/if}

      <!-- The network's status is its own section: one line leads there. -->
      <button type="button" class="status-link" on:click={() => sectionRequest.set(SECTION.network)}>
        {$_('settings.connection.statusLink', {
          default: 'Its nodes, whether they agree, and its validators: under Network',
        })}
        <i class="material-icons" aria-hidden="true">chevron_right</i>
      </button>
    </div>

    <!-- A node run on this computer, where the app can watch one -->
    <NodeHostSettings />

    <!-- Lock, change identity, leave -->
    <AccountActions />
  </div>
</div>

<ReauthDialog bind:this={reauth} />

<style>
  .network-apply {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 12px;
    border-radius: 8px;
    border: 1px solid var(--mdc-theme-primary, #6200ee);
    margin: 4px 0 8px;
  }
  .network-pending,
  .network-chain-move {
    margin: 0;
    font-size: 0.9rem;
    line-height: 1.45;
  }
  .network-chain-move {
    color: var(--mdc-theme-error, #d32f2f);
  }
  .settings-container {
    width: 100%;
    padding: 16px;
    box-sizing: border-box;
    align-items: center;
      max-width: var(--edet-column);
  }

  /* The page is a column of section cards; the sections carry the boxes. */
  .settings-card {
    width: 100%;
    max-width: 600px;
    display: flex;
    flex-direction: column;
    gap: 16px;
    text-align: left;
  }

  .section-title {
    margin: 0 0 8px 0;
    font-size: 1.5rem;
    color: var(--mdc-theme-primary);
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

  .subsetting {
    margin-top: 16px;
  }

  .subsetting-label {
    font-weight: 500;
    margin-bottom: 4px;
    color: var(--mdc-theme-text-secondary-on-surface);
    font-size: 0.9rem;
    display: block;
  }

  :global(.theme-list),
  :global(.format-list) {
      margin-top: 8px;
      border: 1px solid var(--mdc-theme-text-hint-on-background, #f0f0f0);
      border-radius: 4px;
  }

  :global(.dark-theme) :global(.theme-list),
  :global(.dark-theme) :global(.format-list) {
      border-color: rgba(255, 255, 255, 0.1);
  }

  .timezone-select {
    width: 100%;
    margin-top: 8px;
    padding: 12px;
    border: 1px solid var(--mdc-theme-text-hint-on-background, #e0e0e0);
    border-radius: 4px;
    background: var(--mdc-theme-surface, #fff);
    color: var(--mdc-theme-on-surface);
    font-size: 1rem;
    font-family: inherit;
    cursor: pointer;
  }

  .timezone-select:focus {
    outline: none;
    border-color: var(--mdc-theme-primary);
    box-shadow: 0 0 0 2px rgba(98, 0, 238, 0.1);
  }

  :global(.dark-theme) .timezone-select {
    background: #2a2a2a;
    border-color: rgba(255, 255, 255, 0.2);
    color: #fff;
  }

  .timezone-select option {
    background: var(--mdc-theme-surface, #fff);
    color: var(--mdc-theme-on-surface);
  }

  :global(.dark-theme) .timezone-select option {
    background: #2a2a2a;
    color: #fff;
  }

  .preview {
    margin-top: 12px;
    padding: 8px 12px;
    background: var(--mdc-theme-background, #f5f5f5);
    border-radius: 4px;
    border: 1px dashed var(--mdc-theme-text-hint-on-background, #ccc);
  }

  :global(.dark-theme) .preview {
    background: rgba(255, 255, 255, 0.05);
    border-color: rgba(255, 255, 255, 0.1);
  }

  .preview-label {
    font-size: 0.85rem;
    color: var(--mdc-theme-text-secondary-on-surface);
    margin-right: 8px;
  }

  .preview-value {
    font-family: monospace;
    font-weight: 600;
    color: var(--mdc-theme-primary);
  }

  .setting-description {
    margin: 4px 0 12px 0;
    color: var(--mdc-theme-text-secondary-on-surface);
    line-height: 1.5;
    font-size: 0.95rem;


  }

  .identity-row {
    margin-bottom: 12px;
  }

  .identity-address {
    display: flex;
    align-items: center;
    gap: 4px;
    margin-bottom: 12px;
  }

  .identity-address code {
    font-family: monospace;
    font-size: 0.8rem;
    color: var(--mdc-theme-text-secondary-on-surface, #666);
    overflow-wrap: anywhere;
  }

  .copy-btn {
    background: none;
    border: none;
    padding: 2px;
    cursor: pointer;
    color: var(--mdc-theme-text-secondary-on-surface, #999);
    display: inline-flex;
    flex-shrink: 0;
  }

  .copy-btn:hover {
    color: var(--mdc-theme-primary);
  }

  .copy-btn i {
    font-size: 16px;
  }

  .status-link {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    align-self: flex-start;
    background: none;
    border: none;
    padding: 4px 0;
    margin: 0;
    font: inherit;
    font-size: 0.95rem;
    color: var(--mdc-theme-primary);
    cursor: pointer;
    text-align: left;
  }
  .status-link i {
    font-size: 18px;
  }

  .node-url {
    font-family: monospace;
    font-size: 0.85rem;
    color: var(--mdc-theme-text-secondary-on-surface, #666);
    overflow-wrap: anywhere;
  }
</style>
