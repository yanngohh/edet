<script lang="ts">
    /**
     * Support circle: whom your sales pay, and who pays you. Configuring the
     * shares is an action — it opens behind the FAB (→ EditSupportShares).
     *
     * **Support is directed proceeds** (`lib/support.ts`): what a sale brings
     * in pays the supporter's own debts falling due soon first, and each
     * member listed then takes their share of the rest to pay down what
     * they owe, and never more: the rest stays with the supporter. While it lists
     * anyone, the negative debt it holds also runs down into their debts to
     * the community, each part by its stamp (`lib/lapse.ts`). Nobody approves
     * being listed: being paid cannot hurt anybody, so there is nothing on
     * this page for the member to decide about the people who list them.
     */
    import { _ } from 'svelte-i18n';
    import Fab from '@smui/fab';
    import { Icon } from '@smui/common';

    import MemberChip from '../../components/MemberChip.svelte';
    import Explain from '../../components/Explain.svelte';
    import ConfirmMark from '../../components/ConfirmMark.svelte';
    import EditSupportShares from './EditSupportShares.svelte';
    import { confirmMember, type Confirmation } from '../../lib/confirm';
    import { membersList, myMember, networkView } from '../../lib/node';
    import { currentActorId } from '../../lib/actors';
    import { resumeActorChoice } from '../../common/onboardingStore';
    import { memberHue } from '../../lib/display';
    import { epochsAsDays } from '../../lib/epoch';
    import { fadeDays } from '../../lib/lapse';
    import { keptShare } from '../../lib/support';
    import { formatNumber } from '../../common/functions';

    let editing = false;

    $: me = $currentActorId;
    $: mine = $myMember;
    /**
     * **Absent is not empty.** `beneficiaries` and `supporters` sit behind
     * `full_access` in `views/members.rs`, so a read the node did not answer with the
     * viewer credential omits them entirely — and `?? []` then rendered
     * "Nobody lists you yet" over a listing that exists. The page must not say
     * a thing it does not know.
     */
    $: relationshipsVisible = mine?.supporters !== undefined;
    $: viewBens = [...(mine?.beneficiaries ?? [])].sort((a, b) => a.member - b.member);
    /** What stays with this member of a sale's proceeds once every share is
     *  taken (after its own near debts, which come first either way). */
    $: kept = keptShare(viewBens.map((b) => [b.member, b.share] as [number, number]));
    $: addressById = new Map($membersList.map((m) => [m.id, m.address]));
    /** How near a supporter's own debts must fall due to be paid before any
     *  share: served by the node, in epochs, said in days. */
    $: nearDays = epochsAsDays($networkView?.direct_after_own_epochs, $networkView);
    /** How long a listing takes to run down a part of negative debt created
     *  now: the served window, said in days. */
    $: listingDays = fadeDays($networkView?.fade_epochs, $networkView);
    $: pct = (share: number) => formatNumber(share * 100, 1);

    function hueOf(member: number): number {
        return memberHue(addressById.get(member) ?? null, member);
    }

    // **Whether the validators signed the listing this page shows** — both
    // directions of it ride the member's own record (`lib/confirm.ts`).
    let record: Confirmation | null = null;
    $: if (me !== null && mine && mine.id === me) {
        void confirmMember('support', me, mine).then((c) => (record = c));
    }
</script>

{#if editing}
    <EditSupportShares on:close={() => (editing = false)} />
{:else}
    <div class="main-container flex-column">
        <ConfirmMark status={record} />
        <Explain term="beneficiaries" summary={$_('support.summary', { default: 'A share of what your sales bring in, paying down what the people you choose owe.' })}>
            {#if nearDays !== null && listingDays !== null}
                {$_('support.intro', {
                    values: { days: nearDays, listingDays },
                    default: `What a sale brings in pays your own debts falling due within ${nearDays} days first. Each member you list then takes their share of the rest to pay down what they owe, and never more: what they do not owe stays with you, so a member who owes nothing takes nothing until they borrow again. That is how a circle carries a project: it buys what it needs on its own credit, and your sales pay it down. While you list anyone, the negative debt you hold also runs down into their debts to the community, by their shares, each part within ${listingDays} days of the day it was created; what they do not owe stays with you.`,
                })}
            {:else}
                {$_('support.introNoDays', {
                    default: 'What a sale brings in pays your own debts falling due soon first. Each member you list then takes their share of the rest to pay down what they owe, and never more: what they do not owe stays with you, so a member who owes nothing takes nothing until they borrow again. That is how a circle carries a project: it buys what it needs on its own credit, and your sales pay it down. While you list anyone, the negative debt you hold also runs down into their debts to the community, by their shares, each part by a day set when it was created; what they do not owe stays with you.',
                })}
            {/if}
            {$_('support.noConsent', {
                default: 'Listing somebody asks nothing of them: being paid cannot hurt anybody. Paying down their debt stakes them, as any payment does.',
            })}
        </Explain>

        <h3 class="section-title">{$_('support.beneficiariesTitle', { default: 'How your sales are shared' })}</h3>
        {#if !relationshipsVisible}
            <p class="empty">
                {$_('support.sharesUnknown', {
                    default: 'Your breakdown is not visible here — this node answered without your credential.',
                })}
            </p>
        {:else}
            {#if viewBens.length > 0}
                <div
                    class="share-bar"
                    role="img"
                    aria-label={$_('support.sharesBar', { default: 'Distribution of your support shares' })}
                >
                    {#each viewBens as b (b.member)}
                        <div
                            class="share-seg"
                            style={`width: ${b.share * 100}%; background: hsl(${hueOf(b.member)}, 62%, 52%);`}
                            title={`${pct(b.share)}%`}
                        ></div>
                    {/each}
                    {#if kept > 0}
                        <div
                            class="share-seg"
                            style={`width: ${kept * 100}%; background: hsl(${me === null ? 0 : hueOf(me)}, 62%, 52%);`}
                            title={`${pct(kept)}%`}
                        ></div>
                    {/if}
                </div>
            {/if}
            <div class="edge-list">
                {#each viewBens as b (b.member)}
                    <div class="edge-row">
                        <span class="swatch" style={`background: hsl(${hueOf(b.member)}, 62%, 52%);`}></span>
                        <MemberChip memberId={b.member} />
                        <span class="weight">{pct(b.share)}%</span>
                    </div>
                {/each}
                <div class="edge-row">
                    <span class="swatch" style={`background: hsl(${me === null ? 0 : hueOf(me)}, 62%, 52%);`}></span>
                    {#if me !== null}<MemberChip memberId={me} detail={$_('community.you', { default: 'you' })} />{/if}
                    <span class="weight">{pct(kept)}%</span>
                    <span class="pill you">{$_('support.selfPill', { default: 'you keep' })}</span>
                </div>
            </div>
        {/if}

        <h3 class="section-title">{$_('support.supportersTitle', { default: 'People supporting you' })}</h3>
        <Explain
            summary={$_('support.supportersSummary', {
                default: 'These members send you a share of what their sales bring in.',
            })}
        >
            {$_('support.supportersIntro', {
                default:
                    'Their own near debts are paid first; your share of the rest pays down what you owe, earliest due first, or is yours to spend if you owe nothing. Each payment stakes you, as any payment does. It is their listing to change, and nothing here asks anything of you.',
            })}
        </Explain>
        {#if !relationshipsVisible}
            <p class="empty">
                {$_('support.supportersUnknown', {
                    default: 'Who lists you is not visible here — this node answered without your credential.',
                })}
            </p>
        {:else if (mine?.supporters ?? []).length === 0}
            <p class="empty">{$_('support.noSupporters', { default: 'Nobody lists you yet.' })}</p>
        {:else}
            <div class="edge-list">
                {#each mine?.supporters ?? [] as s (s.member)}
                    <div class="edge-row">
                        <MemberChip memberId={s.member} />
                        <span class="weight">{pct(s.share)}%</span>
                        <span class="reach">
                            {$_('support.theirShare', {
                                values: { share: pct(s.share) },
                                default: `${pct(s.share)}% of what their sales bring in, after their own near debts`,
                            })}
                        </span>
                    </div>
                {/each}
            </div>
        {/if}
    </div>

    <!-- Same rule as the trade FAB: offered to everyone, and the first
         signature is what asks for an identity. -->
    <Fab
        color="primary"
        class="fab-edit"
        aria-label={$_('support.edit', { default: 'Edit shares' })}
        title={$_('support.edit', { default: 'Edit shares' })}
        onclick={() => (me === null ? resumeActorChoice() : (editing = true))}
    >
        <Icon class="material-icons">edit</Icon>
    </Fab>
{/if}

<style>
    .main-container {
        width: 100%;
        padding: 16px;
        /* Clear of the FAB below (`global.css`). */
        padding-bottom: var(--edet-fab-clear);
        box-sizing: border-box;
        gap: 14px;
        max-width: var(--edet-column);
    }
    .section-title {
        color: var(--mdc-theme-primary);
        border-bottom: 2px solid var(--mdc-theme-primary);
        padding-bottom: 8px;
        margin: 8px 0 0;
        font-weight: 500;
    }
    .share-bar {
        display: flex;
        height: 14px;
        border-radius: 999px;
        overflow: hidden;
        background: var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.08));
    }
    .share-seg {
        height: 100%;
        transition: width 120ms ease;
    }
    .swatch {
        width: 12px;
        height: 12px;
        border-radius: 3px;
        flex-shrink: 0;
    }
    .edge-list {
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .edge-row {
        display: flex;
        align-items: center;
        gap: 14px;
        padding: 10px 14px;
        border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
        border-radius: 8px;
        background: var(--mdc-theme-surface, #fff);
        flex-wrap: wrap;
    }
    :global(.dark-theme) .edge-row {
        background: #1e1e1e;
        border-color: rgba(255, 255, 255, 0.1);
    }
    .weight {
        font-weight: 600;
        min-width: 48px;
    }
    .pill {
        font-size: 0.72rem;
        padding: 2px 10px;
        border-radius: 999px;
        border: 1px solid currentColor;
    }
    .pill.you { color: #1565c0; }
    :global(.dark-theme) .pill.you { color: #64b5f6; }
    .empty {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .reach {
        flex-basis: 100%;
        font-size: 0.8rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
</style>
