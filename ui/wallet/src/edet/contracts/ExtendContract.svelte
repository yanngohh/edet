<script lang="ts">
    /**
     * **Ask to move an IOU's due date later.** Either of its two parties starts
     * it from the row, names how many days to add, and sends it for signature:
     * the other party signs from Requests, and only then does the date move
     * (`lib/extend.ts` says which rows and which dates the ledger takes). It goes
     * through the same path as a purchase the other side must sign — the
     * pending pool, then Requests — and a request that is still waiting is
     * withdrawn from there.
     *
     * The page reads the live row, not the one tapped: if the row stops being
     * one the ledger would extend while this is open, it says so and offers
     * nothing to send.
     */
    import { createEventDispatcher } from 'svelte';
    import { _ } from 'svelte-i18n';
    import Button, { Label } from '@smui/button';

    import ActionPage from '../../components/ActionPage.svelte';
    import BondNotice from '../../components/BondNotice.svelte';
    import ExtendTerms from '../../components/ExtendTerms.svelte';
    import SigningRow from '../../components/SigningRow.svelte';
    import NumericInput from '../../common/NumericInput.svelte';
    import { tx } from '../../lib/api';
    import { currentActorId } from '../../lib/actors';
    import { memberName } from '../../lib/display';
    import { epochDate } from '../../lib/epoch';
    import { canExtend, counterpartyOf, extendBlocker, extendProblem, latestDueDate } from '../../lib/extend';
    import { contractsList, membersList, networkView } from '../../lib/node';
    import { rejectionMessage, send } from '../../lib/submit';

    /** The contract to extend. */
    export let id: number;

    const dispatch = createEventDispatcher<{ close: void }>();

    let daysStr = '';
    /** Whether the member has typed their own days: until then the field is one term. */
    let typed = false;
    let submitting = false;

    $: me = $currentActorId;
    $: epoch = $networkView?.epoch;
    $: contract = $contractsList.find((c) => c.id === id) ?? null;
    $: other = contract === null ? null : counterpartyOf(contract, me);
    $: otherStatus = other === null ? undefined : $membersList.find((m) => m.id === other)?.status;
    $: open = contract !== null && epoch !== undefined && canExtend(contract, me, epoch, otherStatus);
    // Said to the debtor, whose payments it names; a creditor whose debtor has
    // left reads the plain sentence.
    $: left = contract !== null && contract.debtor === me && extendBlocker(contract, me, otherStatus) === 'left';

    // The days follow the chain's term until the member types their own, and
    // a field they empty stays empty.
    $: if (!typed) daysStr = String($networkView?.min_maturity_epochs ?? 30);
    $: days = Number(daysStr);
    $: newMaturity = contract !== null && Number.isInteger(days) && days >= 1 ? contract.maturity_epoch + days : null;
    $: problem =
        contract !== null && epoch !== undefined && newMaturity !== null
            ? extendProblem(contract, me, epoch, newMaturity, otherStatus)
            : null;
    $: newDate = newMaturity !== null && problem === null ? $epochDate(newMaturity) : null;
    // The plan the bond is quoted on: the variant prices it, not the date.
    $: quotePlan = open && contract !== null ? tx.extend(contract, contract.maturity_epoch + 1) : null;

    async function submit() {
        if (!open || contract === null || newMaturity === null || problem !== null) return;
        submitting = true;
        try {
            if (await send(tx.extend(contract, newMaturity))) dispatch('close');
        } finally {
            submitting = false;
        }
    }
</script>

<ActionPage
    icon="event"
    title={$_('extend.title', { values: { contract: id }, default: `Extend contract #${id}` })}
    on:close={() => dispatch('close')}
>
    {#if contract !== null && open}
        <ExtendTerms {contract} />

        <NumericInput
            integer
            style="width: 100%;"
            min={1}
            bind:value={daysStr}
            on:input={() => (typed = true)}
            label={$_('extend.days', { default: 'Extend by (days)' })}
        />
        {#if newDate !== null}
            <span class="new-date">
                {$_('extend.newDate', { values: { date: newDate }, default: `New due date: ${newDate}` })}
            </span>
        {:else if problem === 'too-long' && epoch !== undefined}
            <p class="refusal" role="alert">
                {rejectionMessage('ET-CTR-008')}
                {$_('extend.latest', {
                    values: { date: $epochDate(latestDueDate(epoch)) },
                    default: `The latest is ${$epochDate(latestDueDate(epoch))}.`,
                })}
            </p>
        {/if}

        {#if other !== null}
            <p class="note">
                {$_('extend.needsSignature', {
                    values: { name: $memberName(other) },
                    default: `${$memberName(other)} signs it too, from their own device. Until they do, the due date stays as it is.`,
                })}
            </p>
        {/if}

        <BondNotice plan={quotePlan} />

        <SigningRow working={submitting}>
            <Button variant="raised" disabled={submitting || newMaturity === null || problem !== null} onclick={submit}>
                <Label>{$_('extend.send', { default: 'Send for signature' })}</Label>
            </Button>
            <Button variant="outlined" disabled={submitting} onclick={() => dispatch('close')}>
                <Label>{$_('common.cancel', { default: 'Cancel' })}</Label>
            </Button>
        </SigningRow>
    {:else if epoch !== undefined}
        {#if left}
            <p class="note">
                {$_('extend.left', {
                    values: { name: $memberName(other) },
                    default: `${$memberName(other)} has left the community: what you pay on this IOU goes to the reserve now, and nobody who would lose by a later date is left to agree to one.`,
                })}
            </p>
        {:else}
            <p class="note">{$_('extend.gone', { default: 'This contract can no longer be extended.' })}</p>
        {/if}
        <div class="button-stack">
            <Button variant="outlined" onclick={() => dispatch('close')}>
                <Label>{$_('common.back', { default: 'Back' })}</Label>
            </Button>
        </div>
    {/if}
</ActionPage>

<style>
    .new-date {
        font-size: 0.9rem;
        font-weight: 500;
    }
    .note {
        margin: 0;
        font-size: 0.9rem;
        line-height: 1.45;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .refusal {
        margin: 0;
        font-size: 0.9rem;
        color: #d32f2f;
    }
    :global(.dark-theme) .refusal {
        color: #e57373;
    }
</style>
