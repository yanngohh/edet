<script lang="ts">
  /**
   * Which network this device acts in — asked BEFORE the key exists.
   *
   * That ordering is the whole reason this step is here. Standing is earned
   * on exactly one ledger: founding is irreversible, there is no merge, and
   * two orders becoming one is a founding rather than a migration, with every
   * stake earned again from nothing. So a member who trades first and picks a
   * network afterwards has nothing to carry over. Asked here, before a key
   * has been anywhere, the choice costs nothing.
   *
   * It also replaces the alternative, which is to
   * silently found a private single-validator chain on published dev keys and
   * let the member trade on it — a dead end nobody was told about.
   */
  import { _ } from 'svelte-i18n';
  import List, { Item, Graphic, Text } from '@smui/list';
  import Button, { Label } from '@smui/button';
  import Textfield from '@smui/textfield';

  import { advance, markNetworkChosen } from '../../common/onboardingStore';
  import { lsSet } from '../../common/safeStorage';
  import { NETWORKS, resolveNodes } from '../../lib/networks';
  import { applyNetworkDraft, currentDraft, draftNeedsProof, fillFromCode, setMove } from '../../lib/networkDraft';
  import NetworkCodeScan from '../../components/NetworkCodeScan.svelte';
  import ReauthDialog from '../../components/ReauthDialog.svelte';

  /**
   * **What the member is choosing, kept apart from what is in force**
   * (`lib/networkDraft.ts`): the declaration's stores persist on subscription
   * and the poll reads them at once, so a field bound to them, or a code
   * scanned into them, would point the app at a network before Continue.
   */
  let draft = currentDraft();
  let reauth: ReauthDialog;

  $: draftNodes = resolveNodes(draft.id, draft.nodes);
  // A named network always has its nodes and its chain id; `custom` has them
  // only once the member has typed both. Nothing to continue to until then:
  // a URL without a chain id is a node, not a network, and the chain id is
  // the one thing this app must never take from the node (`lib/networks.ts`).
  $: ready = draftNodes.length > 0 && (draft.id !== 'custom' || draft.chainId.trim() !== '');
  // **The chain kept and the validators changed** (`networkDraft.ts::setMove`):
  // said before Continue writes it, and Continue again applies it.
  $: validators = setMove(draft);
  let confirmSet = false;
  $: if (!validators) confirmSet = false;

  async function onContinue() {
    if (validators && !confirmSet) {
      confirmSet = true;
      return;
    }
    // Before the first key, choosing is the step itself; a device that
    // already holds an identity proves it is the member's first
    // (`networkDraft.ts::draftNeedsProof`).
    if (draftNeedsProof(draft) && !(await reauth.ask('network'))) return;
    applyNetworkDraft(draft);
    // Persisted so a later launch skips the step. The selection itself is in
    // storage now; this records that a MEMBER made it, which the selection
    // alone cannot say — the store persists its own default the moment it is
    // subscribed.
    lsSet('edet-network-chosen', '1');
    markNetworkChosen();
    advance();
  }
</script>

<div class="step">
  <h2 class="step-title">
    {$_('onboarding.network.title', { default: 'Choose your network' })}
  </h2>
  <p class="step-body">
    {$_('onboarding.network.body', {
      default:
        'edet is not one ledger — it is a community that keeps one. Whatever you build here, the standing others put behind you and the record of what you paid, lives on the network you pick now and cannot be moved to another. Pick the one your community runs.',
    })}
  </p>

  <div class="setting-item">
    <span class="setting-label">{$_('onboarding.network.label', { default: 'Network' })}</span>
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
  </div>

  {#if draft.id === 'custom'}
    <div class="setting-item">
      <NetworkCodeScan bind:nodes={draft.nodes} on:scanned={(e) => (draft = fillFromCode(draft, e.detail))} />
      <Textfield
        label={$_('settings.connection.chain', { default: 'Chain id' })}
        bind:value={draft.chainId}
        style="width: 100%;"
      />
      <p class="step-note">
        {$_('settings.connection.chainHelp', {
          default:
            'The chain id is what every signature from this device binds to. Take it from whoever runs the network — it is in the genesis file, and every node shows it under Network — never from the node you are about to trust: a node that names the chain chooses which ledger you sign for.',
        })}
      </p>
      <Textfield
        label={$_('settings.connection.validatorSet', { default: 'Validator set fingerprint' })}
        bind:value={draft.validatorSet}
        style="width: 100%;"
      />
      <p class="step-note">
        {$_('settings.connection.validatorSetHelp', {
          default:
            'From whoever runs the network, beside the chain id — or carried by a member\'s pay code. Your app believes a figure only when validators holding more than a third of the voting power signed it, and this says which validators those are. A node never chooses it.',
        })}
      </p>
    </div>
  {/if}

  <p class="step-note">
    {#if draftNodes.length > 1}
      {$_('onboarding.network.crosscheck', {
        values: { n: draftNodes.length },
        default: `This network publishes ${draftNodes.length} nodes. Your app compares their state commitments and shows you whether they agree. The figures on screen are what one of them answers — but what you sign, your app computes itself, and it signs for you unattended only on figures that validators holding more than a third of the voting power signed.`,
      })}
    {:else}
      {$_('onboarding.network.single', {
        default:
          'This network publishes one node, so there is nothing to check its answers against. That is fine for a node you run yourself, and a reason to be careful with one you do not.',
      })}
    {/if}
  </p>

  {#if confirmSet && validators}
    <p class="step-note" role="alert">
      {$_('settings.connection.setMove', {
        values: { chain: validators.chain, from: validators.from, to: validators.to },
        default: `The chain stays ${validators.chain}, but these are not the validators this device follows for it: the code names the validator set ${validators.to}, and this device follows ${validators.from}. What you sign under them is valid wherever the chain ${validators.chain} runs, on the ledger these validators keep as on the one you follow now. Apply it only if whoever runs your network gave it to you.`,
      })}
    </p>
  {/if}

  <div class="button-stack">
    <Button variant="raised" onclick={onContinue} disabled={!ready}>
      <Label>{$_('onboarding.network.continue', { default: 'Continue' })}</Label>
    </Button>
  </div>
</div>

<ReauthDialog bind:this={reauth} />

<style>
  .step {
    display: flex;
    flex-direction: column;
    gap: 18px;
    max-width: 640px;
    margin: 0 auto;
  }
  .step-title {
    margin: 0;
    color: var(--mdc-theme-primary);
  }
  .step-body {
    margin: 0;
    color: var(--mdc-theme-text-secondary-on-surface);
    line-height: 1.5;
  }
  .step-note {
    margin: 0;
    font-size: 0.9rem;
    color: var(--mdc-theme-text-secondary-on-surface);
    line-height: 1.5;
  }
  .setting-item {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .setting-label {
    font-weight: 600;
    font-size: 1rem;
    color: var(--mdc-theme-on-surface);
  }
</style>
