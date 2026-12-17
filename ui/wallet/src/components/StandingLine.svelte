<script lang="ts">
    /**
     * **Where the member stands, in one sentence read at a glance**: "The
     * community owes you 120.00", "You owe 80.00, due in 12 days". The home
     * and the buy form lead with it; the Debt card below keeps the figure, its
     * detail and its help.
     *
     * The same two readings the card makes, never a new one: the signed debt
     * (`display.ts::debtFigure`) and the debt that falls due first
     * (`due.ts::nextDue`), put into words by `home.ts::standing`. The first
     * date is said in days where an epoch is a day, and as a date where it is
     * not or the clock is not known yet.
     *
     * **What the levy lent from the member and owes it back is part of where
     * it stands** (`lapse.ts::owedBack`), and its figure is said here, once:
     * a member whose whole negative debt was lent read "You owe nothing, and
     * the community owes you nothing" directly above "Owed back to you:
     * 76.00". Owing nothing, the sentence is what is owed back; otherwise it
     * follows the standing. The block below it on the home explains it and
     * names no figure.
     */
    import { _ } from 'svelte-i18n';

    import type { MemberDetail } from '../lib/api';
    import { debtFigure } from '../lib/display';
    import { nextDue } from '../lib/due';
    import { epochDate, epochIsDay } from '../lib/epoch';
    import { standing } from '../lib/home';
    import { owedBack } from '../lib/lapse';
    import { networkView } from '../lib/node';
    import { formatNumber } from '../common/functions';

    export let member: Pick<MemberDetail, 'debt' | 'balance' | 'owes' | 'levied'>;

    $: debt = debtFigure(member.debt, member.balance);
    $: s = standing(debt, debt > 0 ? nextDue(member.owes, $networkView?.epoch) : null, $networkView?.epoch);
    $: dayClock = epochIsDay($networkView);
    $: amount = s.kind === 'clear' ? '' : formatNumber(s.amount);
    $: due = s.kind === 'due' || s.kind === 'past' ? formatNumber(s.due) : '';
    $: when =
        s.kind !== 'due'
            ? ''
            : s.left !== null && dayClock
              ? s.left === 0
                  ? $_('standing.today', { default: 'today' })
                  : s.left === 1
                    ? $_('standing.tomorrow', { default: 'tomorrow' })
                    : $_('standing.inDays', { values: { days: s.left }, default: `in ${s.left} days` })
              : $_('standing.onDate', { values: { date: $epochDate(s.maturity) }, default: `on ${$epochDate(s.maturity)}` });
    $: lentFigure = owedBack(member);
    $: lent = lentFigure === null ? '' : formatNumber(lentFigure);
    $: standingSentence =
        s.kind === 'owed'
            ? $_('standing.owed', { values: { amount }, default: `The community owes you ${amount}.` })
            : s.kind === 'clear'
              ? lentFigure !== null
                  ? $_('standing.clearLent', { values: { lent }, default: `You owe nothing; ${lent} you lent is owed back to you.` })
                  : $_('standing.clear', { default: 'You owe nothing, and the community owes you nothing.' })
              : s.kind === 'owes'
                ? $_('standing.owes', { values: { amount }, default: `You owe ${amount}.` })
                : s.kind === 'past'
                  ? s.whole
                      ? $_('standing.pastWhole', { values: { amount }, default: `You owe ${amount}, and it is past due.` })
                      : $_('standing.pastPart', { values: { amount, due }, default: `You owe ${amount}, and ${due} of it is past due.` })
                  : s.whole
                    ? $_('standing.dueWhole', { values: { amount, when }, default: `You owe ${amount}, due ${when}.` })
                    : $_('standing.duePart', { values: { amount, due, when }, default: `You owe ${amount}; ${due} of it is due ${when}.` });
    // Beside any other standing, what is owed back follows it.
    $: sentence =
        lentFigure !== null && s.kind !== 'clear'
            ? `${standingSentence} ${$_('standing.lentBack', { values: { lent }, default: `You lent ${lent}, which is owed back to you.` })}`
            : standingSentence;
</script>

<p class="standing" class:past={s.kind === 'past'}>{sentence}</p>

<style>
    .standing {
        margin: 0;
        font-size: 1.15rem;
        font-weight: 600;
        line-height: 1.4;
    }
    .standing.past {
        color: #b71c1c;
    }
    :global(.dark-theme) .standing.past {
        color: #ef9a9a;
    }
</style>
