<script lang="ts">
  /**
   * Account & recovery card (Settings): guardian nomination and pending key
   * rotations (veto / finalize). Leaving is `AccountActions.svelte`.
   *
   * A guardian *requests* a rotation from their own device (Community →
   * member detail); here the account owner sees the pending rotation and
   * can veto it during the window — that veto is the anti-theft boundary.
   */
  import { _ } from 'svelte-i18n';
  import Explain from '../components/Explain.svelte';
  import Button, { Label } from '@smui/button';
  import Checkbox from '@smui/checkbox';
  import FormField from '@smui/form-field';

  import NumericInput from '../common/NumericInput.svelte';

  import MemberChip from '../components/MemberChip.svelte';
  import { myMember, networkView } from '../lib/node';
  import { membersList } from '../lib/node';
  import { epochDate } from '../lib/epoch';
  import { currentActorId } from '../lib/actors';
  import { tx } from '../lib/api';
  import { rotationNotDue, rotationNotDueMessage, send } from '../lib/submit';
  import { errorStore } from '../common/errorStore';

  /**
   * The ledger's own bounds (`apply::register_guardians`): at least
   * `GUARDIAN_MIN` approvals — one guardian alone would be a single key that
   * can take the account — and a veto window of `VETO_WINDOW_EPOCHS` to
   * `MAX_HORIZON_EPOCHS`, since the window is the whole of the time the owner
   * has to notice a rotation they did not ask for. The form defaulted to 1
   * and 3, both of which the ledger refuses.
   */
  const GUARDIAN_MIN = 2;
  const VETO_WINDOW_MIN = 30;
  const VETO_WINDOW_MAX = 10_000;

  let editing = false;
  let chosen: Record<number, boolean> = {};
  let thresholdStr = String(GUARDIAN_MIN);
  let vetoWindowStr = String(VETO_WINDOW_MIN);

  $: me = $myMember;
  $: epoch = $networkView?.epoch ?? 0;
  $: candidates = $membersList.filter((m) => m.id !== $currentActorId && m.status === 'active');
  // Read off the member's own view: the ledger refuses a finalize with one
  // code whatever is missing (`ET-ROT-004`).
  $: rotationReady = rotationNotDue(me, epoch) === null;

  function beginEdit() {
    chosen = {};
    for (const g of me?.guardian?.guardians ?? []) chosen[g] = true;
    thresholdStr = String(me?.guardian?.threshold ?? GUARDIAN_MIN);
    vetoWindowStr = String(me?.guardian?.veto_window_epochs ?? VETO_WINDOW_MIN);
    editing = true;
  }

  async function saveGuardians() {
    if ($currentActorId === null) return;
    const guardians = Object.entries(chosen)
      .filter(([, v]) => v)
      .map(([k]) => Number(k));
    const ok = await send(
      tx.registerGuardians({
        member: $currentActorId,
        guardians,
        threshold: Math.max(GUARDIAN_MIN, Number(thresholdStr) || GUARDIAN_MIN),
        vetoWindowEpochs: Math.min(VETO_WINDOW_MAX, Math.max(VETO_WINDOW_MIN, Number(vetoWindowStr) || VETO_WINDOW_MIN)),
      }),
    );
    if (ok) editing = false;
  }

  async function veto() {
    if ($currentActorId === null) return;
    await send(tx.rotateVeto($currentActorId));
  }

  async function finalize() {
    if ($currentActorId === null) return;
    const why = rotationNotDue(me, epoch);
    if (why) {
      errorStore.pushError(rotationNotDueMessage(why));
      return;
    }
    await send(tx.rotateFinalize($currentActorId));
  }

</script>

<div class="setting-item settings-section flex-column">
  <span class="setting-label">{$_('settings.recovery.title', { default: 'Guardians' })}</span>
  <div class="setting-description">
      <Explain
        term="guardians"
        tone="plain"
        summary={$_('settings.recovery.descriptionSummary', {
          default: 'Guardians together can move your account to a new key if this device is lost.',
        })}
      >
        {$_('settings.recovery.description', {
          default:
            'They are trusted members you nominate in advance. A rotation waits out a veto window during which your current key can block a theft.',
        })}
      </Explain>
  </div>

  {#if me?.guardian && !editing}
    <div class="recovery-box">
      <span class="recovery-line">
        {$_('settings.recovery.current', {
          values: { threshold: me.guardian.threshold, window: me.guardian.veto_window_epochs },
          default: `Any ${me.guardian.threshold} of these guardians can request a rotation; the veto window is ${me.guardian.veto_window_epochs} days.`,
        })}
      </span>
      <div class="guardian-chips">
        {#each me.guardian.guardians as g}
          <MemberChip memberId={g} />
        {/each}
      </div>
    </div>
  {/if}

  {#if me?.pending_rotation}
    <div class="rotation-warning" role="alert">
      <i class="material-icons" aria-hidden="true">warning</i>
      <div class="flex-column">
        <strong>
          {$_('settings.recovery.pendingTitle', { default: 'A key rotation is pending for your account' })}
        </strong>
        <span>
          {$_('settings.recovery.pendingBody', {
            values: { date: $epochDate(me.pending_rotation.opened_epoch) },
            default: `Opened ${$epochDate(me.pending_rotation.opened_epoch)}. If you did not ask your guardians for this, veto it now.`,
          })}
        </span>
        <!-- A veto deletes the request, so a rotation that is shown is one
             that can still take effect; there is no vetoed state to render. -->
        <div class="button-stack">
          <Button variant="raised" onclick={veto}>
            <Label>{$_('settings.recovery.veto', { default: 'Veto this rotation' })}</Label>
          </Button>
          {#if rotationReady}
            <Button variant="outlined" onclick={finalize}>
              <Label>{$_('settings.recovery.finalize', { default: 'Finalize rotation' })}</Label>
            </Button>
          {/if}
        </div>
      </div>
    </div>
  {/if}

  {#if editing}
    <div class="recovery-box">
      <span class="recovery-line">{$_('settings.recovery.pick', { default: 'Pick your guardians:' })}</span>
      <div class="guardian-chips">
        {#each candidates as m (m.id)}
          <FormField>
            <Checkbox bind:checked={chosen[m.id]} />
            {#snippet label()}
                <span><MemberChip memberId={m.id} /></span>
            {/snippet}
          </FormField>
        {/each}
      </div>
      <div class="guardian-numbers">
        <NumericInput
          integer
          min={GUARDIAN_MIN}
          bind:value={thresholdStr}
          label={$_('settings.recovery.threshold', { values: { min: GUARDIAN_MIN }, default: `Required approvals (at least ${GUARDIAN_MIN})` })}
        />
        <NumericInput
          integer
          min={VETO_WINDOW_MIN}
          bind:value={vetoWindowStr}
          label={$_('settings.recovery.vetoWindow', {
            values: { min: VETO_WINDOW_MIN, max: VETO_WINDOW_MAX },
            default: `Veto window (days, ${VETO_WINDOW_MIN}–${VETO_WINDOW_MAX})`,
          })}
        />
      </div>
      <div class="button-stack">
        <Button variant="raised" onclick={saveGuardians}>
          <Label>{$_('settings.recovery.save', { default: 'Save guardians' })}</Label>
        </Button>
        <Button variant="outlined" onclick={() => (editing = false)}>
          <Label>{$_('common.cancel', { default: 'Cancel' })}</Label>
        </Button>
      </div>
    </div>
  {:else}
    <div class="button-stack">
      <Button variant="outlined" onclick={beginEdit} disabled={$currentActorId === null}>
        <Label>
          {me?.guardian
            ? $_('settings.recovery.edit', { default: 'Change guardians' })
            : $_('settings.recovery.setup', { default: 'Nominate guardians' })}
        </Label>
      </Button>
    </div>
  {/if}
</div>

<style>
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
  .recovery-box {
    border: 1px dashed var(--mdc-theme-text-hint-on-background, #ccc);
    border-radius: 8px;
    padding: 12px 16px;
    margin-bottom: 12px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  :global(.dark-theme) .recovery-box {
    border-color: rgba(255, 255, 255, 0.15);
  }
  .recovery-line {
    font-size: 0.9rem;
    color: var(--mdc-theme-text-secondary-on-surface);
  }
  .guardian-chips {
    display: flex;
    flex-wrap: wrap;
    gap: 10px 16px;
  }
  .guardian-numbers {
    display: flex;
    gap: 16px;
    flex-wrap: wrap;
  }
  .rotation-warning {
    display: flex;
    gap: 10px;
    align-items: flex-start;
    border: 1px solid rgba(211, 47, 47, 0.35);
    background: rgba(211, 47, 47, 0.05);
    border-radius: 8px;
    padding: 12px 16px;
    margin-bottom: 12px;
  }
  .rotation-warning i {
    color: var(--mdc-theme-error, #d32f2f);
  }
  .flex-column {
    display: flex;
    flex-direction: column;
  }
</style>
