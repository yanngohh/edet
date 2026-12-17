<script lang="ts">
    /**
     * **What an extension moves**, said from the row itself and never from
     * the request: who owes whom, how much, and the due date it stands at. The
     * new date is the request's own line (`txSummary`) or the form's, so it is
     * not said twice here. Read off this device's rows for the id the request
     * names, and shown beside the ConfirmMark of the record they come from
     * (`lib/confirm.ts`), the way the contract pages show it.
     */
    import { _ } from 'svelte-i18n';

    import ConfirmMark from './ConfirmMark.svelte';
    import CommunityChip from './CommunityChip.svelte';
    import MemberChip from './MemberChip.svelte';
    import { confirmMember, type Confirmation } from '../lib/confirm';
    import type { ContractView } from '../lib/api';
    import { legOwedToCommunity } from '../lib/due';
    import { currentActorId } from '../lib/actors';
    import { contractRounded, othersRounded } from '../lib/display';
    import { epochDate } from '../lib/epoch';
    import { myMember, networkView } from '../lib/node';
    import { formatNumber } from '../common/functions';

    export let contract: ContractView;

    $: me = $currentActorId;
    $: epoch = $networkView?.epoch ?? 0;
    $: left = contract.maturity_epoch - epoch;
    $: rounded = contractRounded(contract, me, $othersRounded);

    let record: Confirmation | null = null;
    $: if (me !== null && $myMember && $myMember.id === me) {
        void confirmMember('record', me, $myMember).then((c) => (record = c));
    }
</script>

<div class="extend-terms">
    <div class="head">
        <span class="parties">
            {#if contract.debtor !== undefined}
                <MemberChip memberId={contract.debtor} size={20} selfLabel={$_('community.you', { default: 'you' })} />
            {/if}
            <i class="material-icons arrow" aria-hidden="true">arrow_forward</i>
            {#if legOwedToCommunity(contract)}
                <CommunityChip size={20} />
            {:else if contract.creditor !== undefined}
                <MemberChip memberId={contract.creditor} size={20} selfLabel={$_('community.you', { default: 'you' })} />
            {/if}
        </span>
        <span class="amount">
            {#if rounded}<span class="sealed-mark" aria-hidden="true">≈</span>{/if}
            {formatNumber(contract.outstanding)}
        </span>
    </div>
    <span class="line" class:overdue={left < 0}>
        {#if left < 0}
            {$_('contracts.overdue', {
                values: { epochs: -left },
                default: `overdue by ${-left} days`,
            })}
        {:else}
            {$_('contracts.due', {
                values: { date: $epochDate(contract.maturity_epoch), left },
                default: `due ${$epochDate(contract.maturity_epoch)} (${left} days left)`,
            })}
        {/if}
    </span>
    <ConfirmMark status={record} />
</div>

<style>
    .extend-terms {
        display: flex;
        flex-direction: column;
        gap: 6px;
        font-size: 0.85rem;
    }
    .head {
        display: flex;
        align-items: center;
        flex-wrap: wrap;
        gap: 6px 14px;
    }
    .parties {
        display: inline-flex;
        align-items: center;
        gap: 6px;
    }
    .arrow {
        font-size: 16px;
        color: var(--mdc-theme-text-secondary-on-surface, #999);
    }
    .amount {
        font-size: 1.1rem;
        font-weight: 600;
    }
    .sealed-mark {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        margin-right: 2px;
    }
    .line {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .line.overdue {
        color: #f9a825;
        font-weight: 600;
    }
</style>
