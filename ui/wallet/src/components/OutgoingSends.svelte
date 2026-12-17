<script lang="ts">
    /**
     * **The payments this member sent to other communities**, each followed by
     * its number through the corridor it went (`GET /corridor/<P>/sends/<me>`,
     * read with this member's credential and answered sealed to its key):
     * "Sent to <chain>" ("… through <partner>" for one carried on past the
     * partner, `sendHeadText`), and where it stands: waiting on the partner, paid,
     * refunded, or lost, and how, read off the corridor's status on
     * `/corridors` (`lib/corridor.ts::sendStatusText`): never settled while the
     * corridor stayed open, or in flight when it closed. The explanation is
     * said once, above the list, behind the line that names what the list is.
     */
    import { _ } from 'svelte-i18n';

    import Explain from './Explain.svelte';
    import { corridorsList, mySends } from '../lib/node';
    import { calendarDate } from '../lib/epoch';
    import { corridorStatusOf, sendHeadText, sendLabel, sendStatusText } from '../lib/corridor';
    import { MINOR } from '../lib/repay';
    import { formatNumber } from '../common/functions';
</script>

{#if $mySends.length > 0}
    <Explain
        tone="plain"
        icon="swap_horiz"
        summary={$_('corridor.sendsTitle', { default: 'Payments to other communities' })}
    >
        {$_('corridor.sendsNote', {
            default:
                'A payment is paid from your negative debt and your cover when it is sent. It is recorded there once whoever it names has signed it, and refunded to you if they do not.',
        })}
        {$_('corridor.sendsLostNote', {
            default:
                'One that community never settles is lost a year after it was sent, and so is one still waiting when the corridor closes: neither comes back.',
        })}
    </Explain>
    <div class="sends">
        {#each $mySends as s (`${s.partner}/${s.n}`)}
            <div class="send" class:paid={sendLabel(s.status) === 'paid'} class:refunded={sendLabel(s.status) === 'refunded' || sendLabel(s.status) === 'lost'}>
                <span class="head">{sendHeadText(s, $_)}</span>
                <span class="amount">{formatNumber(s.amount_minor / MINOR)}</span>
                <span class="day">{$calendarDate(s.day)}</span>
                <span class="status">{sendStatusText(s.status, s.partner, $_, corridorStatusOf($corridorsList, s.partner))}</span>
            </div>
        {/each}
    </div>
{/if}

<style>
    .sends {
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .send {
        display: grid;
        grid-template-columns: 1fr auto;
        gap: 4px 12px;
        padding: 12px 16px;
        border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
        border-left: 4px solid var(--mdc-theme-primary);
        border-radius: 8px;
        background: var(--mdc-theme-surface, #fff);
        font-size: 0.9rem;
    }
    /* The three sides the theme owns; the left one is the card's edge, which
       a `border-color` shorthand here would turn into a pale line. */
    :global(.dark-theme) .send {
        background: #1e1e1e;
        border-top-color: rgba(255, 255, 255, 0.1);
        border-right-color: rgba(255, 255, 255, 0.1);
        border-bottom-color: rgba(255, 255, 255, 0.1);
    }
    .head {
        font-weight: 500;
        overflow-wrap: anywhere;
    }
    .amount {
        text-align: right;
        font-variant-numeric: tabular-nums;
    }
    .day,
    .status {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        font-size: 0.85rem;
    }
    .status {
        text-align: right;
    }
    .paid .status {
        color: var(--mdc-theme-primary, #1565c0);
    }
    .refunded .status {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        font-style: italic;
    }
</style>
