<script lang="ts">
    /**
     * **What a purchase made now with no node answering rests on**, in one
     * line on the buy form (`lib/pass.ts::buyerPlan`): the member's pass, when
     * it was read, the last day it is good, and how much more of what the
     * member buys offline its count can still claim cover for; or, with no
     * pass still good, why — the reason the validators gave, a pass that has
     * ended, or none read yet — and what to do about it where anything can be
     * done. What that means for this purchase is the payment line's to say.
     */
    import { _ } from 'svelte-i18n';

    import type { BuyerPlan } from '../lib/pass';
    import { epochDate } from '../lib/epoch';
    import { formatNumber } from '../common/functions';
    import { MINOR } from '../lib/repay';

    export let plan: BuyerPlan;

    $: text = ((): string => {
        if (plan.pass !== null) {
            const read = $epochDate(plan.pass.readEpoch);
            const end = $epochDate(plan.pass.goodUntil);
            const room = formatNumber(plan.room / MINOR);
            return $_('pass.held', {
                values: { read, end, room },
                default: `Your pass, read on ${read}, is good until ${end}. Up to ${room} more of what you buy with no node answering can be covered.`,
            });
        }
        switch (plan.noPass) {
            case 'ended': {
                const date = plan.endedOn !== null ? $epochDate(plan.endedOn) : '—';
                return $_('pass.none.ended', {
                    values: { date },
                    default: `Your pass was good until ${date}, and no node has answered since to read another.`,
                });
            }
            case 'not-active':
                return $_('pass.none.notActive', { default: 'The validators give no pass while your account is not active.' });
            case 'leaving':
                return $_('pass.none.leaving', {
                    default: 'The validators give no pass while you are leaving the community; Stay, in Settings, calls leaving off.',
                });
            case 'empty':
                return $_('pass.none.empty', {
                    default:
                        'The validators give no pass while your account holds nothing and waits to be retired; a purchase or a sale made while a node answers keeps it.',
                });
            case 'rotation':
                return $_('pass.none.rotation', {
                    default: 'The validators give no pass while a key rotation is pending for your account.',
                });
            case 'keys':
                return $_('pass.none.keys', { default: 'The validators cannot name in a pass the keys your account signs with.' });
            case 'unanswered':
                return $_('pass.none.unanswered', {
                    default:
                        'Too few validators answered with the same pass the last time this device asked; it asks again while a node answers.',
                });
            default:
                return $_('pass.none.unread', { default: 'You hold no pass yet: this device reads one by itself while a node answers.' });
        }
    })();
</script>

<p class="pass-line" class:none={plan.pass === null}>
    <i class="material-icons" aria-hidden="true">{plan.pass !== null ? 'badge' : 'block'}</i>
    <span>{text}</span>
</p>

<style>
    .pass-line {
        display: flex;
        align-items: flex-start;
        gap: 8px;
        margin: 0;
        font-size: 0.85rem;
        line-height: 1.45;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .pass-line i {
        font-size: 18px;
    }
    .pass-line.none {
        color: #e65100;
    }
    :global(.dark-theme) .pass-line.none {
        color: #ffcc80;
    }
</style>
