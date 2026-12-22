<script lang="ts">
    /**
     * **What this member owes, and to whom.** A debt is paid by selling, to
     * anybody. Whatever the member is paid pays down what they owe before any
     * of it is theirs to hold — earliest due first, the part owed to the
     * community before an IOU to its holder (`crates/state/src/sale/`) — so
     * nobody has to buy anything back from them and nothing waits on a
     * creditor's signature. What the page adds is the date, and the one-line
     * reason it matters. The one act is moving an IOU's date later, which its
     * creditor signs too (`ExtendContract.svelte`). A row with an extension
     * already waiting for a signature says so and offers no second one.
     */
    import { _ } from 'svelte-i18n';
    import Button, { Label } from '@smui/button';

    import ContractCard from './ContractCard.svelte';
    import ExtendContract from './ExtendContract.svelte';
    import MemberChip from '../../components/MemberChip.svelte';
    import Explain from '../../components/Explain.svelte';
    import ConfirmMark from '../../components/ConfirmMark.svelte';
    import { confirmMember, type Confirmation } from '../../lib/confirm';
    import { contractsList, membersList, myMember as ownRecord, networkView, pendingView } from '../../lib/node';
    import { currentActorId } from '../../lib/actors';
    import { epochDate } from '../../lib/epoch';
    import { behindAmount, dueNow, ownLeg, ownLentLeg, ownPartlyLentLeg, owedToWhom } from '../../lib/due';
    import { memberName } from '../../lib/display';
    import { canExtend, counterpartyOf, extendBlocker, extensionWaiting } from '../../lib/extend';
    import { formatNumber } from '../../common/functions';
    import type { ContractView } from '../../lib/api';

    let showClosed = false;
    /** The contract whose extension is being asked for, or none. */
    let extending: number | null = null;
    /** The requests an extension may already be waiting among. */
    $: requests = [...($pendingView?.mine ?? []), ...($pendingView?.awaiting_me ?? [])];

    $: me = $currentActorId;
    $: epoch = $networkView?.epoch;
    /** The other party of a row, and its status as the member list serves it. */
    $: otherOf = (c: ContractView) => counterpartyOf(c, me);
    $: statusOf = (c: ContractView) => {
        const other = otherOf(c);
        return other === null ? undefined : $membersList.find((m) => m.id === other)?.status;
    };
    $: mine = me === null ? [] : $contractsList.filter((c) => c.debtor === me).sort((a, b) => b.id - a.id);
    $: open = mine.filter((c) => c.status === 'active' || c.status === 'expired');
    $: closed = mine.filter((c) => c.status !== 'active' && c.status !== 'expired');
    /**
     * **First purchases this member stands behind and is not owed**: a
     * newcomer it bought from, whose purchase from somebody else is covered on
     * its standing (`ContractView.guarantor`). Nothing it owes yet, and the
     * one place it can see what it does owe if that newcomer does not pay;
     * an inviter's own rows are under Receivables.
     */
    $: behind =
        me === null
            ? []
            : $contractsList
                  .filter((c) => c.guarantor === me && c.creditor !== me && c.debtor !== me)
                  .filter((c) => c.status === 'active' || c.status === 'expired')
                  .sort((a, b) => b.id - a.id);

    /**
     * **What each row's line under it says**: a lent leg and the hand-back, a
     * leg in its term and its date, a default and its cure, or how a debt is
     * paid down. The list shows each sentence the first time it occurs.
     */
    $: hintFor = (c: ContractView): string =>
        ownLentLeg(c, me)
            ? $_('myContracts.levyHint', {
                  default:
                      "Your share of a default you stood behind, unpaid past its date: over the term after it the community's reserve and its members' negative debt lent all of it, a slice each day, and you owe it back. What your sales pay on it, and what the defaulter pays on the debt you hold, goes back through the reserve to the members who lent it, by what each lent. Until it is paid it is a default on your record, with no free actions, and what the default drew on your standing stays held only until your share is paid: by your sales, by what the defaulter pays, which pays your share first, or at once by a negative debt you hold.",
              })
            : ownPartlyLentLeg(c, me)
              ? $_('myContracts.lendingHint', {
                    default:
                        "Your share of a default you stood behind, past its date: each day of the term after it, the community's reserve and its members' negative debt lend a slice of what is still owed to the community, and you owe what they lend back to them. What your sales pay on it, and what the defaulter pays on the debt you hold, pays what is owed back first, and that goes back through the reserve to the members who lent it, by what each lent. Until it is paid it is a default on your record, with no free actions, and what the default drew on your standing stays held only until your share is paid: by your sales, by what the defaulter pays, which pays your share first, or at once by a negative debt you hold.",
                })
              : ownLeg(c, me)
                ? $_('myContracts.legHint', {
                      values: { date: $epochDate(c.maturity_epoch) },
                      default: `Your share of a default you stood behind: what the defaulter owed is now owed to you, and this is what you owe the community for it. Your sales pay it, earliest due first, and what the defaulter pays you pays it before anything else; buying from the defaulter pays down only what they owe you beyond it. Still unpaid on ${$epochDate(c.maturity_epoch)}, the community's reserve and its members' negative debt lend it a slice each day over the term after it, and you owe what they lend back to them, a default on your record until you do.`,
                  })
                : c.status === 'expired'
                  ? $_('myContracts.cureHint', {
                        default: 'Defaulted. What you are paid still pays it down, and paying it in full cures the default.',
                    })
                  : $_('myContracts.paybackHint', {
                        default: 'Paid down by what you are paid, your earliest-due debts first.',
                    });
    $: hints = open.map(hintFor);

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
        <Explain
            term="contract"
            summary={$_('myContracts.summary', { default: 'Debts you owe. What you are paid pays them down.' })}
        >
            {$_('myContracts.intro', {
                default:
                    'Sell to anybody: what you are paid goes to your earliest-due debts first — the part owed to the community, then any IOU to whoever holds it — and only what is left becomes your negative debt. Nobody has to buy anything back from you. An IOU is also paid down when its holder buys from you.',
            })}
        </Explain>

        <!-- **What falls due, before the list.** The date is the ledger's and the
             member's attention is not: every default whose debtor held the cash
             was a debtor nobody had told. -->
        {#if $dueNow.length > 0}
            <div class="due-block" role="status">
                <div class="due-title">
                    <i class="material-icons" aria-hidden="true">event</i>
                    {$_('myContracts.dueTitle', { default: 'Falling due' })}
                </div>
                <ul class="due-list">
                    {#each $dueNow as n (n.contract.id)}
                        <li class:past={n.state === 'past'}>
                            <span class="due-id">#{n.contract.id}</span>
                            <span class="due-amount"
                                >{formatNumber(n.state === 'behind' ? behindAmount(n.contract) : n.contract.outstanding)}</span
                            >
                            {#if n.state === 'behind'}
                                <!-- **What lands on this member if it is not paid**: a
                                     newcomer's first purchase on its standing, named by
                                     its debtor (`due.ts::behindAmount`). -->
                                {#if n.contract.debtor !== undefined}
                                    <MemberChip memberId={n.contract.debtor} size={18} />
                                {/if}
                                <span class="due-to">{$_('myContracts.toBehind', { default: 'first purchase you stand behind' })}</span>
                            {:else if ownLeg(n.contract, me) || ownPartlyLentLeg(n.contract, me)}
                                <span class="due-to">{$_('myContracts.toLeg', { default: 'your share of a default' })}</span>
                            {:else if owedToWhom(n.contract).kind === 'community'}
                                <span class="due-to">{$_('myContracts.toCommunity', { default: 'to the community' })}</span>
                            {:else if owedToWhom(n.contract).kind === 'levy'}
                                <span class="due-to">{$_('myContracts.toLevy', { default: 'owed back to members' })}</span>
                            {:else if n.contract.creditor !== undefined}
                                <MemberChip memberId={n.contract.creditor} size={18} />
                            {/if}
                            <span class="due-when">
                                {#if n.state === 'past'}
                                    {$_('myContracts.duePast', { default: 'past due' })}
                                {:else if n.left <= 0}
                                    {$_('myContracts.dueToday', { default: 'due today' })}
                                {:else}
                                    {$_('myContracts.dueIn', {
                                        values: { days: n.left, date: $epochDate(n.contract.maturity_epoch) },
                                        default: `due ${$epochDate(n.contract.maturity_epoch)}, in ${n.left} days`,
                                    })}
                                {/if}
                            </span>
                        </li>
                    {/each}
                </ul>
            </div>
        {/if}

        {#if open.length === 0}
            <p class="empty">{$_('myContracts.empty', { default: 'You owe nothing right now.' })}</p>
        {/if}

        <div class="list">
            {#each open as c, i (c.id)}
                <ContractCard contract={c}>
                    <!-- **Each explanation once**: a hint the list has already
                         shown on a row above is not repeated under every row like
                         it — three defaults read the same two sentences three
                         times on a phone screen. -->
                    {#if hints.indexOf(hints[i]) === i}
                        <p class="payback-hint" class:cure={c.status === 'expired'}>{hints[i]}</p>
                    {/if}
                    {#if epoch !== undefined && canExtend(c, me, epoch, statusOf(c)) && extensionWaiting(c, requests)}
                        <p class="extend-waiting">
                            {$_('extend.waiting', { default: 'An extension is waiting for a signature.' })}
                        </p>
                    {:else if epoch !== undefined && extendBlocker(c, me, statusOf(c)) === 'left'}
                        <p class="extend-waiting">
                            {$_('extend.left', {
                                values: { name: $memberName(otherOf(c)) },
                                default: `${$memberName(otherOf(c))} has left the community: what you pay on this IOU goes to the reserve now, and nobody who would lose by a later date is left to agree to one.`,
                            })}
                        </p>
                    {:else if epoch !== undefined && canExtend(c, me, epoch, statusOf(c))}
                        <div class="actions">
                            <Button variant="outlined" onclick={() => (extending = c.id)}>
                                <Label>{$_('extend.action', { default: 'Extend' })}</Label>
                            </Button>
                        </div>
                    {/if}
                </ContractCard>
            {/each}
        </div>

        {#if behind.length > 0}
            <h3 class="behind-title">{$_('myContracts.behindTitle', { default: 'First purchases you stand behind' })}</h3>
            <div class="list">
                {#each behind as c (c.id)}
                    <ContractCard contract={c} />
                {/each}
            </div>
        {/if}

        {#if closed.length > 0}
            <button class="toggle-closed" type="button" on:click={() => (showClosed = !showClosed)}>
                {showClosed
                    ? $_('myContracts.hideClosed', { default: 'Hide closed contracts' })
                    : closed.length === 1
                      ? $_('myContracts.showClosedOne', { default: 'Show 1 closed contract' })
                      : $_('myContracts.showClosed', { values: { count: closed.length }, default: `Show ${closed.length} closed contracts` })}
            </button>
            {#if showClosed}
                <div class="list">
                    {#each closed as c (c.id)}
                        <ContractCard contract={c} />
                    {/each}
                </div>
            {/if}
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
    .behind-title {
        margin: 8px 0 0;
        font-size: 1rem;
        font-weight: 600;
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
    .payback-hint {
        margin: 0;
        font-size: 0.82rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        line-height: 1.45;
    }
    .payback-hint.cure {
        color: #d32f2f;
    }
    :global(.dark-theme) .payback-hint.cure {
        color: #e57373;
    }
    .empty {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .due-block {
        border: 1px solid #f9a825;
        border-radius: 8px;
        padding: 10px 14px;
        display: flex;
        flex-direction: column;
        gap: 6px;
        background: var(--mdc-theme-surface, #fff);
    }
    :global(.dark-theme) .due-block {
        background: #1e1e1e;
    }
    .due-title {
        display: flex;
        align-items: center;
        gap: 6px;
        font-weight: 600;
    }
    .due-title .material-icons {
        color: #f9a825;
        font-size: 1.2em;
    }
    .due-list {
        list-style: none;
        margin: 0;
        padding: 0;
        display: flex;
        flex-direction: column;
        gap: 4px;
    }
    .due-list li {
        display: flex;
        align-items: center;
        gap: 8px;
        flex-wrap: wrap;
        font-size: 0.9rem;
    }
    .due-list li.past .due-when {
        color: #d32f2f;
        font-weight: 600;
    }
    :global(.dark-theme) .due-list li.past .due-when {
        color: #e57373;
    }
    .due-id {
        font-family: monospace;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .due-amount {
        font-weight: 600;
    }
    .due-when,
    .due-to {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .toggle-closed {
        background: none;
        border: none;
        color: var(--mdc-theme-primary);
        cursor: pointer;
        font: inherit;
        text-align: left;
        padding: 4px 0;
    }
</style>
