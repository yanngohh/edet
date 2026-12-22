<script lang="ts">
    /**
     * **The IOUs this member holds**, read-only: what a buyer owed it past
     * what the community covered, an award a panel made it, a claim it took
     * over as a seed member. The covered part of a purchase is not here —
     * the seller was paid for it at once, and the buyer owes it to the
     * community. An IOU is paid to its holder from whatever its debtor is paid
     * later, or netted when the holder buys from the debtor; nobody has to do
     * anything for either, so the page shows them. What it does offer is an
     * arbiter's duty, which is a person's to discharge, and moving an IOU's
     * date later, which its debtor signs too (`ExtendContract.svelte`). A row
     * with an extension already waiting for a signature says so and offers no
     * second one.
     */
    import { _ } from 'svelte-i18n';
    import Button, { Label } from '@smui/button';

    import ContractCard from './ContractCard.svelte';
    import ExtendContract from './ExtendContract.svelte';
    import Explain from '../../components/Explain.svelte';
    import ConfirmMark from '../../components/ConfirmMark.svelte';
    import { confirmMember, type Confirmation } from '../../lib/confirm';
    import NumericInput from '../../common/NumericInput.svelte';
    import { contractsList, membersList, myMember as ownRecord, networkView, pendingView } from '../../lib/node';
    import { currentActorId } from '../../lib/actors';
    import { tx, type ContractView } from '../../lib/api';
    import { panelDuties as dutiesOf } from '../../lib/arbitration';
    import { canExtend, counterpartyOf, extensionWaiting } from '../../lib/extend';
    import { send } from '../../lib/submit';
    import { parseNumber } from '../../common/functions';
    import { errorStore } from '../../common/errorStore';

    let attestFor: number | null = null;
    /** The contract whose extension is being asked for, or none. */
    let extending: number | null = null;
    /** The requests an extension may already be waiting among. */
    $: requests = [...($pendingView?.mine ?? []), ...($pendingView?.awaiting_me ?? [])];
    let attestAmountStr = '';
    let busy = false;

    $: me = $currentActorId;
    /** The other party's status as the member list serves it. */
    $: statusOf = (c: ContractView) => {
        const other = counterpartyOf(c, me);
        return other === null ? undefined : $membersList.find((m) => m.id === other)?.status;
    };
    $: epoch = $networkView?.epoch ?? 0;
    /** The ledger's day, once it has answered: an extension is bounded by it. */
    $: today = $networkView?.epoch;
    /** Open rows where this member is the creditor and something is owed to
     *  it: the IOUs it holds, earliest due first. */
    $: held =
        me === null
            ? []
            : $contractsList
                  .filter(
                      (c) =>
                          c.creditor === me &&
                          c.debtor !== me &&
                          (c.status === 'active' || c.status === 'expired') &&
                          (c.creditor_part ?? 0) > 0,
                  )
                  .sort((a, b) => a.maturity_epoch - b.maturity_epoch || a.id - b.id);
    // Panel duties: every contract whose consented panel names me and whose
    // window is still open, WHATEVER its status. The award is the buyer's
    // remedy for non-delivery, which a buyer who paid in full needs as much
    // as one who owes — listing only defaults hid the panel for exactly the
    // case it exists for. See `lib/arbitration.ts`.
    $: panelDuties = dutiesOf($contractsList, me, epoch);

    // No "mark as defaulted" here: the epoch sweep marks every debt that is
    // unpaid past its due date at the next boundary (`apply::sweep_cranks`),
    // so nobody has to — and the button offered a choice the ledger had
    // already made.

    async function attest(c: ContractView) {
        if (me === null) return;
        // An empty field is not a finding of zero: nothing is prefilled, so
        // the arbiter types the figure, zero included.
        const amount = attestAmountStr.trim() === '' ? NaN : parseNumber(attestAmountStr);
        if (!(amount >= 0)) {
            errorStore.pushError(
                $_('receivables.attestEmpty', { default: 'Enter the amount you find justified — 0 if it was delivered.' }),
            );
            return;
        }
        busy = true;
        try {
            if (await send(tx.arbAttest(c, me, amount))) {
                attestFor = null;
            }
        } finally {
            busy = false;
        }
    }

    // **Whether the validators signed the record this page shows**: what the
    // member owes and is owed, and when — the reading node's word unless more
    // than a third of the voting power vouched for the same (`lib/confirm.ts`).
    let record: Confirmation | null = null;
    $: if (me !== null && $ownRecord) {
        void confirmMember('record', me, $ownRecord).then((c) => (record = c));
    }
</script>

{#if extending !== null}
    <ExtendContract id={extending} on:close={() => (extending = null)} />
{:else}
    <div class="main-container flex-column">
        <ConfirmMark status={record} />
        <Explain term="iou" summary={$_('receivables.summary', { default: 'What members owe you.' })}>
            {$_('receivables.intro', {
                default:
                    'What a buyer owes you past what the community covered, an award a panel made you, a debt you took over for a default you stood behind, or a covered debt your negative debt carried over. Each is paid to you from whatever its debtor is paid later, earliest due first, or paid down when you buy from them — nobody has to do anything for it. Nobody else stands behind an IOU: unpaid after its date it is marked a default, and it is still paid to you if the debtor is paid again.',
            })}
        </Explain>

        {#if held.length === 0}
            <p class="empty">{$_('receivables.empty', { default: 'Nobody owes you anything right now.' })}</p>
        {/if}

        <div class="list">
            {#each held as c (c.id)}
                <ContractCard contract={c}>
                    {#if c.status === 'expired'}
                        <Explain
                            tone="notice"
                            icon="info"
                            summary={$_('receivables.expiredSummary', {
                                default: 'Defaulted — still paid to you from whatever they are paid.',
                            })}
                        >
                            {$_('receivables.expiredNote', {
                                default: 'Buying from them pays it down at once, and paid in full the default is cured on both sides.',
                            })}
                        </Explain>
                    {/if}
                    {#if today !== undefined && canExtend(c, me, today, statusOf(c)) && extensionWaiting(c, requests)}
                        <p class="extend-waiting">
                            {$_('extend.waiting', { default: 'An extension is waiting for a signature.' })}
                        </p>
                    {:else if today !== undefined && canExtend(c, me, today, statusOf(c))}
                        <div class="actions">
                            <Button variant="outlined" onclick={() => (extending = c.id)}>
                                <Label>{$_('extend.action', { default: 'Extend' })}</Label>
                            </Button>
                        </div>
                    {/if}
                </ContractCard>
            {/each}
        </div>

        {#if panelDuties.length > 0}
            <h3 class="section-title">{$_('receivables.panelTitle', { default: 'Panel duties — you are an arbiter' })}</h3>
            <Explain summary={$_('receivables.panelSummary', { default: 'These contracts name you on their arbitration panel, and its window is still open.' })}>
                {$_('receivables.panelIntro', {
                    default:
                        "Both parties consented to the panel. Attest the amount the buyer should get back for what was not delivered — zero if it was. When the window closes, and only if at least the quorum attested, the median of every attestation is what the seller pays the buyer back, up to the agreed ceiling and never more than the amount: from the seller's negative debt first, and as an IOU the buyer holds for the rest.",
                })}
            </Explain>
            <div class="list">
                {#each panelDuties as c (c.id)}
                    <ContractCard contract={c}>
                        <div class="actions">
                            {#if me !== null && (c.arb_attested ?? []).includes(me)}
                                <span class="attested">{$_('receivables.attested', { default: 'You have attested.' })}</span>
                            {:else if attestFor === c.id}
                                <div class="form-stack">
                                    <NumericInput bind:value={attestAmountStr} label={$_('receivables.attestAmount', { default: 'Justified amount' })} />
                                    <div class="button-stack">
                                    <Button variant="raised" disabled={busy} onclick={() => attest(c)}>
                                        <Label>{$_('receivables.attest', { default: 'Attest' })}</Label>
                                    </Button>
                                    <Button variant="outlined" onclick={() => (attestFor = null)}>
                                        <Label>{$_('common.cancel', { default: 'Cancel' })}</Label>
                                    </Button>
                                    </div>
                                </div>
                            {:else}
                                <!-- Nothing prefilled: the figure is the arbiter's
                                     own finding, and a balance offered as its
                                     default reads as the answer. -->
                                <div class="button-stack">
                                <Button
                                      variant="outlined"
                                      onclick={() => {
                                          attestFor = c.id;
                                          attestAmountStr = '';
                                      }}
                                  >
                                      <Label>{$_('receivables.attestOpen', { default: 'Review & attest' })}</Label>
                                  </Button>
                                </div>
                            {/if}
                        </div>
                    </ContractCard>
                {/each}
            </div>
        {/if}

    </div>
{/if}

<style>
    .main-container {
        width: 100%;
        padding: 16px;
        box-sizing: border-box;
        gap: 14px;
        max-width: var(--edet-column);
    }
    .list {
        display: flex;
        flex-direction: column;
        gap: 10px;
    }
    .actions {
        display: flex;
        gap: 8px;
        flex-wrap: wrap;
        align-items: center;
    }
    .extend-waiting {
        margin: 0;
        font-size: 0.82rem;
        line-height: 1.45;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .attested {
        font-size: 0.85rem;
        color: #2e7d32;
    }
    .empty {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .section-title {
        color: var(--mdc-theme-primary);
        border-bottom: 2px solid var(--mdc-theme-primary);
        padding-bottom: 8px;
        margin: 8px 0 0;
        font-weight: 500;
    }
</style>
