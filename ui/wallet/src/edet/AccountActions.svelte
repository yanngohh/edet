<script lang="ts">
  /**
   * **Leave, change identity, lock**: the three ways out, one stack, last in
   * Settings, the most final first.
   *
   * - **Lock now** shuts an open vault on purpose: the same shutting
   *   `lib/relock.ts` does after five minutes away, asked for in front of the
   *   app. Only a vault opened under a passphrase can be locked: with none,
   *   the device key alone opens it. The confirmation says the passphrase is
   *   asked again and, where the acceptance rule is on, that the rule stops
   *   signing until it is.
   * - **Change identity** removes the identity this device acts as and opens
   *   "Who are you?". One identity a device: what it removes comes back only
   *   from its recovery phrase, so it asks a fresh proof (`reauth.ts`), names
   *   the identity in it, and the removal spends the proof
   *   (`actors.ts::forgetSecret`, `clearPendingSecret`). Holding none, it
   *   only opens the choice.
   * - **Leaving takes two acts** (`apply::exit`). The first asks to leave:
   *   free, confirmed here, and dated `EXIT_DELAY_EPOCHS` ahead
   *   (`MemberDetail.exit_at`), so every purchase signed against the account
   *   with no node answering reaches the ledger first; meanwhile the member
   *   trades as before, the validators give it no pass, and **Stay** calls it
   *   off (`tx.stay`, bonded). Once the day has come, the second act leaves
   *   the community: what it gives up is said before the proof is asked — the
   *   IOUs others still owe the member (`repay.ts::iousHeldBy`), whose
   *   payments go to the community's reserve once it has left, and, for a
   *   suspended member, the negative debt it holds and may not spend, which
   *   its exit sweeps into the reserve (an active member is refused until it
   *   spends it), and purchases still waiting on this device for the ledger
   *   (`cosigned.ts`), which it would refuse once the member has left — and
   *   the plan spends the proof (`guarded.ts::exitPlan`).
   */
  import { _ } from 'svelte-i18n';
  import Button, { Label } from '@smui/button';

  import Explain from '../components/Explain.svelte';
  import ReauthDialog from '../components/ReauthDialog.svelte';
  import MoveBalance from './wallet/MoveBalance.svelte';
  import { formatNumber } from '../common/functions';
  import { resumeActorChoice } from '../common/onboardingStore';
  import { lockState } from '../common/vault';
  import { clearActor, clearPendingSecret, currentActorId, forgetSecret, holdsSecret, keyring, pendingIdentity } from '../lib/actors';
  import { bytesToHex, derivePublicKey } from '../lib/crypto';
  import { memberName } from '../lib/display';
  import { exitPlan } from '../lib/guarded';
  import { myMember, networkView } from '../lib/node';
  import { tx } from '../lib/api';
  import { stillWaiting, waitingPurchases } from '../lib/cosigned';
  import { epochDate } from '../lib/epoch';
  import { EXIT_DELAY_EPOCHS } from '../lib/pass';
  import { acceptancePolicy } from '../lib/policy';
  import { relockNow } from '../lib/relock';
  import { iousHeldBy } from '../lib/repay';
  import { send } from '../lib/submit';

  let asking = false;
  /** The first act's confirmation is open. */
  let askingToLeave = false;
  let leaving = false;
  let reauth: ReauthDialog;

  /** The day a pending exit falls due, or null with none asked for (or none served). */
  $: exitAt = typeof $myMember?.exit_at === 'number' ? $myMember.exit_at : null;
  $: epoch = $networkView?.epoch;
  /** The second act's day has come. */
  $: exitDue = exitAt !== null && typeof epoch === 'number' && epoch >= exitAt;
  /** Purchases signed with no node answering that have not reached the ledger. */
  $: waitingHere = $waitingPurchases.filter(stillWaiting).length;

  $: givenUp = iousHeldBy($myMember?.owed, $currentActorId);
  /** The negative debt a suspended member gives up by leaving: it may not
   *  spend it, and an exit sends it to the reserve. Nothing for an active
   *  member, who spends it first. */
  $: balanceGivenUp = $myMember?.status === 'suspended' ? Math.max(0, $myMember?.balance ?? 0) : 0;
  $: acting = $keyring !== null && $currentActorId !== null && holdsSecret($currentActorId);
  $: holdsAny = acting || $pendingIdentity !== null;

  function lockNow(): void {
    asking = false;
    relockNow();
  }

  /** The identity a removal names: its display name, or its key while it has no account. */
  function whoIsHere(): string {
    const id = $currentActorId;
    if (id !== null && acting) return $memberName(id);
    const secret = $pendingIdentity;
    if (secret === null) return '';
    const hex = bytesToHex(derivePublicKey(secret));
    return `${hex.slice(0, 8)}…${hex.slice(-4)}`;
  }

  async function changeIdentity(): Promise<void> {
    if (!holdsAny) {
      resumeActorChoice();
      return;
    }
    const who = whoIsHere();
    const what = $_('settings.account.changeProof', {
      values: { who },
      default: `${who} is removed from this device. Without its recovery phrase it cannot come back here.`,
    });
    if (!(await reauth.ask('forget', what))) return;
    const id = $currentActorId;
    if (id !== null && acting) forgetSecret(id);
    else clearPendingSecret();
    clearActor();
    resumeActorChoice();
  }

  /** The first act: ask to leave, once confirmed. Free, and Stay undoes it. */
  async function askToLeave(): Promise<void> {
    const id = $currentActorId;
    askingToLeave = false;
    if (id === null) return;
    leaving = true;
    try {
      await send(tx.exit(id));
    } finally {
      leaving = false;
    }
  }

  /** Call the exit off. */
  async function stay(): Promise<void> {
    const id = $currentActorId;
    if (id === null) return;
    leaving = true;
    try {
      await send(tx.stay(id));
    } finally {
      leaving = false;
    }
  }

  /** The second act, once its day has come: a fresh proof, then the exit. */
  async function exitMembership(): Promise<void> {
    const id = $currentActorId;
    if (id === null) return;
    if (!(await reauth.ask('exit'))) return;
    if (await send(exitPlan(id))) {
      clearActor();
    }
  }
</script>

<div class="setting-item settings-section flex-column">
  <span class="setting-label">{$_('settings.account.title', { default: 'Leave, change or lock' })}</span>
  <div class="setting-description">
    <Explain
      tone="plain"
      summary={$_('settings.account.summary', {
        default: 'Leave the community, put another identity on this device, or lock the app.',
      })}
    >
      <p class="explain-part">
        {$_('settings.recovery.exitBody', {
          values: { days: EXIT_DELAY_EPOCHS },
          default: `Leaving takes two steps, ${EXIT_DELAY_EPOCHS} days apart. First you ask to leave: it is free, you trade as before meanwhile, and Stay calls it off; but the validators give you no new pass while you wait, so once the one you hold ends, the community covers nothing you buy with no node answering. The wait lets every purchase signed against your account with no node answering reach the ledger first. Then you leave: you must carry no debt and no open default, hold no negative debt while you are active — spend it first; if you are suspended, what you hold goes to the community's reserve — have no bond of yours still set aside, have no arbitration panel of yours still open, stand behind no newcomer's first purchase that is still open, you must have withdrawn any seed you declared, and the community must still have enough validators without you. Anything owed back to you from the community's operations is given up when you leave, and so is any IOU still owed to you: what its debtor pays on it goes to the community's reserve. Your history stays on the ledger. A key that has left cannot rejoin as itself; an account retired for being empty can.`,
        })}
      </p>
      <p class="explain-part">
        {$_('settings.account.changeBody', {
          default:
            'Changing identity removes the one this device holds and lets you create or restore another. Your account stays on the ledger; only its recovery phrase brings it back to a device.',
        })}
      </p>
      <p class="explain-part">
        {$_('settings.lock.description', {
          default: 'Shuts your vault on this device until your passphrase is entered again. Your keys and history stay here.',
        })}
        {#if $lockState !== 'unlocked'}
          {$_('settings.lock.noPassphrase', {
            default: 'Locking needs a vault passphrase, set under Backup & security: without one this device opens the vault by itself.',
          })}
        {/if}
      </p>
    </Explain>
  </div>
  <MoveBalance />
  {#if balanceGivenUp > 0}
    <p class="exit-ious">
      {$_('settings.recovery.exitBalance', {
        values: { amount: formatNumber(balanceGivenUp) },
        default: `You are suspended and cannot spend the negative debt you hold (${formatNumber(balanceGivenUp)}): leaving gives it up, and it goes to the community's reserve.`,
      })}
    </p>
  {/if}
  {#if givenUp > 0}
    <p class="exit-ious">
      {$_('settings.recovery.exitIous', {
        values: { amount: formatNumber(givenUp) },
        default: `IOUs others still owe you (${formatNumber(givenUp)}) are given up: what they pay on them goes to the community's reserve.`,
      })}
    </p>
  {/if}
  {#if exitAt !== null}
    <p class="exit-pending">
      {#if exitDue}
        {$_('settings.recovery.exitDue', { default: 'You asked to leave, and the wait is over: you can leave now, or stay.' })}
      {:else}
        {$_('settings.recovery.exitPending', {
          values: { date: $epochDate(exitAt) },
          default: `You asked to leave. You can leave from ${$epochDate(exitAt)}; until then, Stay calls it off.`,
        })}
      {/if}
    </p>
    {#if exitDue && waitingHere > 0}
      <p class="exit-ious">
        {$_('settings.recovery.exitWaiting', {
          default: 'Purchases signed with no node answering still wait on this device: if you leave before they reach the ledger, it refuses them.',
        })}
      </p>
    {/if}
  {/if}
  <div class="button-stack">
    {#if exitAt === null}
      <Button variant="outlined" onclick={() => (askingToLeave = true)} disabled={$currentActorId === null || leaving}>
        <Label>{$_('settings.recovery.exitAsk', { default: 'Ask to leave' })}</Label>
      </Button>
    {:else}
      <Button variant="outlined" onclick={stay} disabled={$currentActorId === null || leaving}>
        <Label>{$_('settings.recovery.stay', { default: 'Stay' })}</Label>
      </Button>
      {#if exitDue}
        <Button variant="outlined" onclick={exitMembership} disabled={$currentActorId === null || leaving}>
          <Label>{$_('settings.recovery.exit', { default: 'Leave the community' })}</Label>
        </Button>
      {/if}
    {/if}
    <Button variant="outlined" onclick={changeIdentity}>
      <Label>
        {#if holdsAny}
          {$_('settings.account.change', { default: 'Change identity' })}
        {:else}
          {$_('settings.account.setUp', { default: 'Set up an identity' })}
        {/if}
      </Label>
    </Button>
    <Button variant="outlined" onclick={() => (asking = true)} disabled={$lockState !== 'unlocked'}>
      <Label>{$_('settings.lock.button', { default: 'Lock now' })}</Label>
    </Button>
  </div>
</div>

{#if askingToLeave && typeof epoch === 'number'}
  <div class="lock-overlay" role="alertdialog" aria-modal="true" aria-labelledby="exit-title" aria-describedby="exit-body">
    <div class="lock-shell">
      <h3 id="exit-title" class="lock-title">{$_('settings.recovery.exitAskTitle', { default: 'Ask to leave?' })}</h3>
      <p id="exit-body" class="lock-body">
        {$_('settings.recovery.exitAskBody', {
          values: { date: $epochDate(epoch + EXIT_DELAY_EPOCHS) },
          default: `You can leave from ${$epochDate(epoch + EXIT_DELAY_EPOCHS)}. Until then you trade as before, and Stay calls it off; but the validators give you no new pass, so once the one you hold ends, the community covers nothing you buy with no node answering.`,
        })}
      </p>
      <div class="button-stack">
        <Button variant="outlined" onclick={() => (askingToLeave = false)}>
          <Label>{$_('common.cancel', { default: 'Cancel' })}</Label>
        </Button>
        <Button variant="raised" onclick={askToLeave}>
          <Label>{$_('settings.recovery.exitAsk', { default: 'Ask to leave' })}</Label>
        </Button>
      </div>
    </div>
  </div>
{/if}

{#if asking}
  <div class="lock-overlay" role="alertdialog" aria-modal="true" aria-labelledby="lock-title" aria-describedby="lock-body">
    <div class="lock-shell">
      <h3 id="lock-title" class="lock-title">{$_('settings.lock.confirmTitle', { default: 'Lock the app?' })}</h3>
      <p id="lock-body" class="lock-body">
        {$_('settings.lock.confirmBody', { default: "You'll have to re-enter your passphrase to open it again." })}
      </p>
      {#if $acceptancePolicy.auto}
        <p class="lock-note">
          {$_('settings.lock.confirmRule', { default: 'Your acceptance rule stops signing for you until you do.' })}
        </p>
      {/if}
      <div class="button-stack">
        <Button variant="outlined" onclick={() => (asking = false)}>
          <Label>{$_('common.cancel', { default: 'Cancel' })}</Label>
        </Button>
        <Button variant="raised" onclick={lockNow}>
          <Label>{$_('settings.lock.confirm', { default: 'Lock' })}</Label>
        </Button>
      </div>
    </div>
  </div>
{/if}

<ReauthDialog bind:this={reauth} />

<style>
  /* The section's own look, as in `Settings.svelte`: a component's styles do
     not reach another's markup. */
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
  .explain-part {
    margin: 0 0 8px;
  }
  .exit-pending {
    margin: 0 0 12px;
    font-size: 0.9rem;
    line-height: 1.45;
  }
  .exit-ious {
    margin: 0 0 12px;
    font-size: 0.9rem;
    line-height: 1.45;
    color: #e65100;
  }
  :global(.dark-theme) .exit-ious {
    color: #ffcc80;
  }
  .lock-overlay {
    position: fixed;
    inset: 0;
    z-index: 6000;
    background: rgba(0, 0, 0, 0.6);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
    /* Below the offline ribbon, which is above this layer (`lib/ribbon.ts`). */
    padding-top: calc(16px + var(--edet-ribbon, 0px));
  }
  .lock-shell {
    background: var(--mdc-theme-surface, #fff);
    border-radius: 12px;
    padding: 16px;
    width: min(440px, 100%);
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  :global(.dark-theme) .lock-shell {
    background: #1e1e1e;
  }
  .lock-title {
    margin: 0;
    color: var(--mdc-theme-primary);
    font-size: 1.1rem;
  }
  .lock-body {
    margin: 0;
    font-weight: 500;
  }
  .lock-note {
    margin: 0;
    font-size: 0.9rem;
    color: var(--mdc-theme-text-secondary-on-surface, #666);
    line-height: 1.45;
  }
</style>
