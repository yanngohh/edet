<script lang="ts">
    import { _ } from 'svelte-i18n';

    import type { ContractView } from '../../lib/api';
    import { contractsList, networkView } from '../../lib/node';
    import { awardOf } from '../../lib/arbitration';
    import { currentActorId } from '../../lib/actors';
    import { contractRounded, memberName, othersRounded } from '../../lib/display';
    import { epochDate } from '../../lib/epoch';
    import { legOwedToCommunity, lendingPhrase, ownLeg, ownLentLeg, owedToWhom } from '../../lib/due';
    import { formatNumber } from '../../common/functions';
    import CommunityChip from '../../components/CommunityChip.svelte';
    import MemberChip from '../../components/MemberChip.svelte';

    export let contract: ContractView;

    $: epoch = $networkView?.epoch ?? 0;
    $: overdue = contract.status === 'active' && epoch > contract.maturity_epoch;
    $: epochsLeft = contract.maturity_epoch - epoch;
    // Exact for a party to the contract, and for a validator; rounded up
    // for anybody else while `SealAmounts` is on (`lib/display.ts`).
    $: rounded = contractRounded(contract, $currentActorId, $othersRounded);
    /** Whom what is still owed goes to: the community, the creditor, or both
     *  — which is what decides where a payment on it goes. A closed row owes
     *  nothing, so it says nothing about it. */
    $: open = contract.outstanding > 0;
    $: owed = owedToWhom(contract);
    /** The member that invited the debtor and stands behind this, its first
     *  purchase (`guarantor`, served to the parties): told from the side the
     *  viewer is on, and gone once the cover is paid or the loss has landed. */
    $: guarantorName = typeof contract.guarantor === 'number' ? $memberName(contract.guarantor) : '';
    /** **The panel purchase this row is the award of** (`arbitration.ts::awardOf`):
     *  without it the seller read a debt it never bought, and the buyer a sale. */
    $: awardFrom = awardOf(contract, $contractsList);
    /**
     * **The viewer's own lent leg** (`due.ts::ownLentLeg`): its share of a
     * default it stood behind, left unpaid past its date and lent whole, a
     * slice each day over the term after it, by the reserve and the members'
     * negative debt; partly lent, the parts line says what is owed back and
     * what is still owed to the community. It names the viewer on both sides, so
     * the head reads "you → you"; the line under it says what that is and
     * what pays it.
     */
    $: ownLevy = open && ownLentLeg(contract, $currentActorId);
    /** **The viewer's own leg, in its term** (`due.ts::ownLeg`): owed to the
     *  community, and past its date lent rather than stepped in for, so the
     *  pill's sentence is the leg's and not a purchase's. */
    $: ownTermLeg = open && ownLeg(contract, $currentActorId);
    /**
     * **A pill's explanation, reachable by touch.** Each pill carries its
     * sentence as a `title`, which a pointer hovers and a finger never sees:
     * on a handset the words were unreachable. Tapping a pill shows the same
     * sentence under the row, and tapping it again hides it.
     */
    let noteOf: string | null = null;
    const toggle = (title: string) => (noteOf = noteOf === title ? null : title);
    $: partlyTitle = $_('contracts.partlyCoveredTitle', {
        default: 'The covered part is owed to the community: whatever the debtor is paid next pays it down first. The rest is an IOU its creditor holds alone.',
    });
    $: levyTitle = $_('contracts.levyTitle', {
        default: "A share of a default, left unpaid past its date by the member that stood behind it and lent a slice each day over the term after it by the community's reserve and its members' negative debt: still that member's own debt, owed back to them, and its sales pay it first. Nobody holds it.",
    });
    $: lendingTitle = $_('contracts.lendingTitle', {
        default: "A share of a default past its date, lent a slice each day over the term after it by the community's reserve and its members' negative debt: what they have lent is owed back to them, the rest is still owed to the community. Still the debt of the member that stood behind it, whose sales pay it, what is owed back first. Nobody holds it.",
    });
    $: coveredTitle = $_('contracts.coveredTitle', {
        default: 'Owed to the community, not to a person: whatever the debtor is paid next pays it down, and nobody holds it. Past its date it may be carried over a term; then whoever stood behind it steps in.',
    });
    $: legTitle = $_('contracts.legTitle', {
        default: "Your share of a default you stood behind, owed to the community for two terms and paid by your sales. Still unpaid on its date, the community's reserve and its members' negative debt lend it a slice each day over the term after it, and you owe what they lend back to them. Nobody holds it.",
    });
    $: iouTitle = $_('contracts.iouTitle', {
        default: "An IOU: owed to its creditor alone, paid down by what the debtor is paid later, or when the creditor buys from them. Nobody else stands behind it — which is how trade beyond anybody's standing begins.",
    });
    /** Told to its holder in the second person: "the member holding it now"
     *  read as somebody else to the member that is. */
    $: carriedTitle =
        typeof contract.creditor === 'number' && contract.creditor === $currentActorId
            ? $_('contracts.carriedTitleHolder', {
                  default: "Unpaid on its due date, this part of it was paid to the community from your negative debt past its date. It is owed to you for one more term, paid down by whatever the debtor is paid, or when you buy from them. Unpaid again, the community pays you back and it is a default, as it would have been on its date.",
              })
            : $_('contracts.carriedTitle', {
                  default: "Unpaid on its due date, this part of it was paid to the community by the member holding it now, from negative debt past its date. It is owed to that member for one more term, paid down by whatever the debtor is paid, or when that member buys from them. Unpaid again, the community pays that member back and it is a default, as it would have been on its date.",
              });
    $: paidTitle = $_('contracts.paidTitle', {
        default: "Paid in full when it was made, from what the seller owed the buyer and the buyer's negative debt: nothing was ever owed, and it stays as the record of the purchase.",
    });
    $: arbTitle = $_('contracts.arbTitle', { default: 'Arbitration panel agreed when the purchase was signed' });
</script>

<div class="contract-card" class:overdue class:expired={contract.status === 'expired'}>
    <div class="contract-head">
        <span class="contract-id">#{contract.id}</span>
        <span class="contract-parties">
            {#if contract.debtor !== undefined}
                <MemberChip memberId={contract.debtor} size={20} selfLabel={$_('community.you', { default: 'you' })} />
            {:else}
                <span class="member-chip-hidden">{$_('contracts.hiddenParty', { default: '(hidden)' })}</span>
            {/if}
            <i class="material-icons arrow" aria-hidden="true">arrow_forward</i>
            {#if legOwedToCommunity(contract)}
                <!-- A share of a default is owed to the community, not to its
                     own debtor (`due.ts::legOwedToCommunity`). -->
                <CommunityChip size={20} />
            {:else if contract.creditor !== undefined}
                <MemberChip memberId={contract.creditor} size={20} selfLabel={$_('community.you', { default: 'you' })} />
            {:else}
                <span class="member-chip-hidden">{$_('contracts.hiddenParty', { default: '(hidden)' })}</span>
            {/if}
        </span>
        <span class="pills">
            <span class="pill status-{contract.status}">
                {$_('contracts.status.' + contract.status, { default: contract.status })}
            </span>
            <!--
                Whom it is owed to is shown on EVERY open row, not only the
                unusual one. Marking only the exception teaches a member that
                the unmarked case is "normal" rather than "owed to the
                community", and the whole difference between the two is who
                stands behind it and whom a payment reaches.
            -->
            {#if open && owed.kind === 'both'}
                <button type="button" class="pill partly" title={partlyTitle} aria-expanded={noteOf === partlyTitle} on:click={() => toggle(partlyTitle)}>
                    {$_('contracts.partlyCovered', { default: 'partly covered' })}
                </button>
            {:else if open && owed.kind === 'lending'}
                <button type="button" class="pill levy" title={lendingTitle} aria-expanded={noteOf === lendingTitle} on:click={() => toggle(lendingTitle)}>
                    {$_('contracts.lending', { default: 'partly owed back to members' })}
                </button>
            {:else if open && owed.kind === 'levy'}
                <button type="button" class="pill levy" title={levyTitle} aria-expanded={noteOf === levyTitle} on:click={() => toggle(levyTitle)}>
                    {$_('contracts.levy', { default: 'owed back to members' })}
                </button>
            {:else if ownTermLeg}
                <button type="button" class="pill covered" title={legTitle} aria-expanded={noteOf === legTitle} on:click={() => toggle(legTitle)}>
                    {$_('contracts.covered', { default: 'to the community' })}
                </button>
            {:else if open && owed.kind === 'carried'}
                <button type="button" class="pill covered" title={carriedTitle} aria-expanded={noteOf === carriedTitle} on:click={() => toggle(carriedTitle)}>
                    {$_('contracts.carried', { default: 'carried over' })}
                </button>
            {:else if open && owed.kind === 'community'}
                <button type="button" class="pill covered" title={coveredTitle} aria-expanded={noteOf === coveredTitle} on:click={() => toggle(coveredTitle)}>
                    {$_('contracts.covered', { default: 'to the community' })}
                </button>
            {:else if open}
                <button type="button" class="pill uncovered" title={iouTitle} aria-expanded={noteOf === iouTitle} on:click={() => toggle(iouTitle)}>
                    {$_('contracts.iou', { default: 'IOU' })}
                </button>
            {/if}
            {#if contract.owed === 'paid'}
                <button type="button" class="pill paid" title={paidTitle} aria-expanded={noteOf === paidTitle} on:click={() => toggle(paidTitle)}>
                    {$_('contracts.paid', { default: 'paid in full' })}
                </button>
            {/if}
            {#if contract.arb}
                <button type="button" class="pill arb" title={arbTitle} aria-expanded={noteOf === arbTitle} on:click={() => toggle(arbTitle)}>
                    {$_('contracts.arb', { default: 'arbitration' })}
                </button>
            {/if}
        </span>
    </div>

    {#if noteOf !== null}
        <p class="pill-note">{noteOf}</p>
    {/if}

    <div class="contract-body">
        <span
            class="amount"
            title={rounded
                ? $_('contracts.sealedTitle', {
                      default: 'Rounded up to conceal the exact figure — not the precise amount.',
                  })
                : undefined}
        >
            {#if rounded}<span class="sealed-mark" aria-hidden="true">≈</span>{/if}
            {formatNumber(contract.outstanding)}
            {#if contract.outstanding !== contract.original}
                <span class="of-original">/ {formatNumber(contract.original)}</span>
            {/if}
        </span>
        <span class="maturity" class:overdue-text={overdue}>
            {#if contract.status === 'active'}
                {#if overdue}
                    {$_('contracts.overdue', {
                        values: { epochs: epoch - contract.maturity_epoch },
                        default: `overdue by ${epoch - contract.maturity_epoch} days`,
                    })}
                {:else}
                    {$_('contracts.due', {
                        values: { date: $epochDate(contract.maturity_epoch), left: epochsLeft },
                        default: `due ${$epochDate(contract.maturity_epoch)} (${epochsLeft} days left)`,
                    })}
                {/if}
            {:else}
                {$_('contracts.createdAt', {
                    values: { date: $epochDate(contract.created_epoch) },
                    default: `created ${$epochDate(contract.created_epoch)}`,
                })}
            {/if}
        </span>
    </div>

    <!-- **The two parts, where both are open**: what any balance the debtor
         receives pays down first, and what is the creditor's alone. -->
    {#if open && owed.kind === 'both'}
        <p class="parts-line">
            {#if rounded}<span class="sealed-mark" aria-hidden="true">≈</span>{/if}
            {$_('contracts.parts', {
                values: { community: formatNumber(owed.community), iou: formatNumber(owed.creditor) },
                default: `${formatNumber(owed.community)} to the community · ${formatNumber(owed.creditor)} IOU to`,
            })}
            {#if contract.creditor !== undefined}
                <MemberChip memberId={contract.creditor} size={18} />
            {/if}
        </p>
    {:else if open && owed.kind === 'lending'}
        <!-- **A leg the levy is lending**: what it has lent is owed back to
             the members it took from, the rest still to the community — never
             an IOU to the seed member itself. -->
        <p class="parts-line">
            {#if rounded}<span class="sealed-mark" aria-hidden="true">≈</span>{/if}
            {lendingPhrase(owed, $_)}
        </p>
    {/if}

    <!-- **The viewer's own lent leg**, said where it is listed: what it owes,
         and that the viewer's sales pay it first. -->
    {#if ownLevy}
        <p class="guarantor-line">
            {$_('contracts.levyYours', {
                values: { amount: formatNumber(contract.outstanding) },
                default: `Owed back to members: ${formatNumber(contract.outstanding)}. Your sales pay this first.`,
            })}
        </p>
    {/if}

    <!-- **Who stands behind a first purchase**: the inviter holds the loss
         if the debtor does not pay, and the row said "to the community"
         without a word of it. -->
    {#if open && typeof contract.guarantor === 'number'}
        <p class="guarantor-line">
            {#if $currentActorId !== null && $currentActorId === contract.debtor}
                {$_('contracts.guarantorDebtor', {
                    values: { name: guarantorName },
                    default: `Your first purchase, covered on ${guarantorName}'s standing: if you do not pay, they owe the community what it covered and you then owe it to them.`,
                })}
            {:else if $currentActorId !== null && $currentActorId === contract.guarantor}
                {$_('contracts.guarantorYou', {
                    default: 'Their first purchase, covered on your standing: if they do not pay, you owe the community what it covered and they then owe it to you.',
                })}
            {:else}
                {$_('contracts.guarantorOther', {
                    values: { name: guarantorName },
                    default: `The debtor's first purchase, covered on ${guarantorName}'s standing.`,
                })}
            {/if}
        </p>
    {/if}

    {#if awardFrom}
        <p class="arb-line">
            {$_('contracts.awardOf', { values: { id: awardFrom.id }, default: `Awarded by the panel on #${awardFrom.id}.` })}
        </p>
    {/if}

    <!-- The panel's terms, where the viewer may see them: its window runs
         from the contract's creation (`lib/arbitration.ts`), and it resolves
         itself when that closes — nobody has to ask for it. -->
    {#if contract.arb}
        <p class="arb-line">
            {#if contract.arb_awarded && (contract.arb_award ?? 0) > 0}
                {$_('contracts.arbAwarded', {
                    values: { amount: formatNumber(contract.arb_award ?? 0) },
                    default: `Arbitration: its window has closed, and the panel awarded the buyer ${formatNumber(contract.arb_award ?? 0)}.`,
                })}
            {:else if contract.arb_awarded}
                {$_('contracts.arbResolved', { default: 'Arbitration: its window has closed and the panel is resolved.' })}
            {:else}
                {$_('contracts.arbLine', {
                    values: {
                        quorum: contract.arb.quorum,
                        count: contract.arb.arbiters.length,
                        date: $epochDate(contract.created_epoch + contract.arb.window_epochs),
                        cap: formatNumber(contract.arb.award_cap),
                        attested: (contract.arb_attested ?? []).length,
                    },
                    default: `Arbitration: at least ${contract.arb.quorum} of ${contract.arb.arbiters.length} must attest by ${$epochDate(contract.created_epoch + contract.arb.window_epochs)} · award ceiling ${formatNumber(contract.arb.award_cap)} · ${(contract.arb_attested ?? []).length} attested so far`,
                })}
            {/if}
        </p>
    {/if}

    <slot />
</div>

<style>
    .member-chip-hidden {
        font-size: 0.85rem;
        font-style: italic;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .contract-card {
        border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
        border-left: 4px solid var(--mdc-theme-primary);
        border-radius: 8px;
        padding: 12px 16px;
        background: var(--mdc-theme-surface, #fff);
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    /* The three sides the theme owns; the left one belongs to the status
       modifiers below. This one happened to render correctly — `.overdue` ties
       on specificity and wins on source order — which is exactly why it is
       worth making structural rather than leaving it to the order of the file. */
    :global(.dark-theme) .contract-card {
        background: #1e1e1e;
        border-top-color: rgba(255, 255, 255, 0.1);
        border-right-color: rgba(255, 255, 255, 0.1);
        border-bottom-color: rgba(255, 255, 255, 0.1);
    }
    .contract-card.overdue {
        border-left-color: #f9a825;
    }
    .contract-card.expired {
        border-left-color: #d32f2f;
    }
    .contract-head {
        display: flex;
        align-items: center;
        gap: 10px;
        flex-wrap: wrap;
    }
    .contract-id {
        font-family: monospace;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .contract-parties {
        display: inline-flex;
        align-items: center;
        gap: 6px;
    }
    .arrow {
        font-size: 16px;
        color: var(--mdc-theme-text-secondary-on-surface, #999);
    }
    .pills {
        margin-left: auto;
        display: inline-flex;
        gap: 6px;
        flex-wrap: wrap;
    }
    .pill {
        font-size: 0.72rem;
        padding: 2px 8px;
        border-radius: 999px;
        border: 1px solid currentColor;
        text-transform: lowercase;
    }
    /* A pill is a button now, so a finger can open its sentence; it keeps
       the look of the label it was. */
    button.pill {
        font: inherit;
        font-size: 0.72rem;
        background: transparent;
        cursor: pointer;
        line-height: inherit;
    }
    button.pill[aria-expanded='true'] {
        outline: 2px solid currentColor;
        outline-offset: 1px;
    }
    .pill-note {
        margin: 0;
        font-size: 0.82rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .covered { background: #e8f5e9; color: #2e7d32; }
    .partly { background: #fffde7; color: #8d6e00; }
    .uncovered { background: #fff3e0; color: #e65100; }
    .levy { background: #e3f2fd; color: #1565c0; }
    :global(.dark-theme) .covered { background: #1b3d1e; color: #a5d6a7; }
    :global(.dark-theme) .partly { background: #3a3510; color: #fff59d; }
    :global(.dark-theme) .uncovered { background: #3d2a12; color: #ffcc80; }
    :global(.dark-theme) .levy { background: #10263d; color: #90caf9; }
    .status-active { color: #2e7d32; }
    .status-expired { color: #d32f2f; }
    .status-settled, .status-cured { color: #616161; }
    .pill.arb { color: #ef6c00; }
    .pill.paid { color: #616161; }
    .arb-line {
        margin: 0;
        font-size: 0.8rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    :global(.dark-theme) .status-active { color: #81c784; }
    :global(.dark-theme) .status-expired { color: #e57373; }
    :global(.dark-theme) .status-settled, :global(.dark-theme) .status-cured { color: #bdbdbd; }
    :global(.dark-theme) .pill.arb { color: #ffb74d; }
    :global(.dark-theme) .pill.paid { color: #bdbdbd; }
    .contract-body {
        display: flex;
        align-items: baseline;
        gap: 14px;
        flex-wrap: wrap;
    }
    .amount {
        font-size: 1.25rem;
        font-weight: 600;
    }
    .of-original {
        font-size: 0.85rem;
        font-weight: 400;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .sealed-mark {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        margin-right: 2px;
    }
    .maturity {
        font-size: 0.85rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .overdue-text {
        color: #f9a825;
        font-weight: 600;
    }
    .guarantor-line {
        margin: 0;
        font-size: 0.82rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .parts-line {
        margin: 0;
        display: flex;
        align-items: center;
        gap: 6px;
        flex-wrap: wrap;
        font-size: 0.82rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
</style>
