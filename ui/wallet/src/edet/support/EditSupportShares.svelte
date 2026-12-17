<script lang="ts">
    /**
     * Support configuration (Support → FAB): the waterfill editor for how
     * your sales are shared. The rows always total 100%, and your own row is
     * what you keep — the rest of every sale's proceeds, once your near debts
     * are paid, goes to the members you list, each at their share
     * (`lib/support.ts`). The ledger takes the others' shares and refuses one
     * naming you, so your row is shown and never sent.
     */
    import { _ } from 'svelte-i18n';
    import { createEventDispatcher } from 'svelte';
    import Button, { Label } from '@smui/button';
    import IconButton from '@smui/icon-button';
    import Slider from '../../components/AppSlider.svelte';

    import ActionPage from '../../components/ActionPage.svelte';
    import BondNotice from '../../components/BondNotice.svelte';
    import MemberChip from '../../components/MemberChip.svelte';
    import AddressInput from '../../components/AddressInput.svelte';
    import { firstLoadDone, membersList, myMember } from '../../lib/node';
    import { currentActorId } from '../../lib/actors';
    import { memberHue, memberName } from '../../lib/display';
    import { errorStore } from '../../common/errorStore';
    import { tx } from '../../lib/api';
    import { send } from '../../lib/submit';
    import { formatNumber, formatPercentage } from '../../common/functions';
    import { listingEntries, MAX_BENEFICIARIES, shareProblem } from '../../lib/support';
    import { appendShare, normalizeShares, rebalanceShares, removeShare, SHARE_PRECISION } from '../../lib/waterfill';

    interface Row {
        member: number;
        share: number; // 0..1, all rows total 1
    }

    const dispatch = createEventDispatcher<{ close: void }>();

    let rows: Row[] = [];
    let newMember: number | null = null;
    /** The picker itself, so the field can be emptied once its value is used. */
    let addressField: AddressInput;
    let busy = false;

    $: me = $currentActorId;
    $: addressById = new Map($membersList.map((m) => [m.id, m.address]));
    /** Everybody listed but the member: the ledger's bound is on these. */
    $: listed = rows.filter((r) => r.member !== me).length;

    function hueOf(member: number): number {
        return memberHue(addressById.get(member) ?? null, member);
    }

    /**
     * Initialise the editor once, from the listing on the ledger: the member's
     * own row is what the listed shares leave.
     *
     * **Driven by the reactive block below, never called from the script
     * body.** `$: me = $currentActorId` is assigned during the component's
     * first UPDATE, which runs after the instance script — so a top-level
     * `initialise()` read `me` as `undefined`, and `=== null` does not catch
     * `undefined`, which put a row with no member into the listing.
     */
    function initialise(): void {
        if (me == null) return;
        const bens = ($myMember?.beneficiaries ?? []).filter((b) => b.member !== me);
        const given = bens.reduce((sum, b) => sum + b.share, 0);
        const list: Row[] = [{ member: me, share: Math.max(0, 1 - given) }, ...bens.map((b) => ({ member: b.member, share: b.share }))];
        list.sort((a, b) => (a.member === me ? -1 : b.member === me ? 1 : a.member - b.member));
        const shares = normalizeShares(list.map((r) => r.share));
        rows = list.map((r, i) => ({ member: r.member, share: shares[i] }));
    }

    let initialised = false;
    /**
     * `firstLoadDone` as well as the id, because initialising before the member
     * view has landed reads an EMPTY beneficiary list — and saving that would
     * erase a listing the member already has.
     */
    $: if (!initialised && me != null && $firstLoadDone) {
        initialise();
        initialised = true;
    }

    function onSlider(i: number) {
        const shares = rebalanceShares(rows.map((r) => r.share), i);
        rows = rows.map((r, j) => ({ ...r, share: shares[j] }));
    }

    /**
     * `member` defaults to whatever the input resolved to, and is passed
     * explicitly by the scan: a `bind:` propagates on the next update, so the
     * scan's own id has to travel with its event rather than be read back.
     */
    function addRow(member: number | null = newMember) {
        if (member === null || rows.some((r) => r.member === member)) return;
        if (listed >= MAX_BENEFICIARIES) {
            errorStore.pushError(
                $_('support.tooMany', {
                    values: { max: MAX_BENEFICIARIES },
                    default: `A listing names at most ${MAX_BENEFICIARIES} members.`,
                }),
            );
            return;
        }
        const shares = appendShare(rows.map((r) => r.share));
        const added = member;
        rows = [...rows.map((r, j) => ({ ...r, share: shares[j] })), { member: added, share: shares[shares.length - 1] }];
        newMember = null;
        // The address is in the list now; leaving it in the box invites a
        // second Add that the duplicate guard would silently swallow.
        addressField?.clear();
    }

    function removeRow(i: number) {
        if (rows[i].member === me) return; // the kept share stays; set it to 0 instead
        const shares = removeShare(rows.map((r) => r.share), i);
        rows = rows.filter((_, j) => j !== i).map((r, j) => ({ ...r, share: shares[j] }));
    }

    async function save() {
        if (me == null) return;
        const dust = 1 / SHARE_PRECISION / 2;
        // **A row at 0% is not saved, so say so rather than drop it.**
        // `appendShare` starts a new beneficiary at 0% by design — the member
        // raises the slider afterwards — and a share must be above zero to be
        // listed at all. Adding somebody and saving without touching their
        // slider would otherwise write nothing and say nothing about it. Your
        // OWN row is exempt: 0% there says every share of your sales goes to
        // your circle once your near debts are paid.
        const dropped = rows.filter((r) => r.member !== me && r.share <= dust);
        if (dropped.length > 0) {
            errorStore.pushError(
                $_('support.zeroShare', {
                    values: { member: $memberName(dropped[0].member) },
                    default: `${$memberName(dropped[0].member)} is at 0% and would not be listed — raise their share, or remove them.`,
                }),
            );
            return;
        }
        const entries = listingEntries(rows, me, dust);
        // The ledger's own rules, asked before anything is signed.
        if (shareProblem(entries, me) !== null) {
            errorStore.pushError(
                $_('support.badListing', {
                    default: 'Each share must be above 0% and the shares together at most 100%, and you cannot list yourself.',
                }),
            );
            return;
        }
        busy = true;
        try {
            if (await send(tx.listBeneficiaries(me, entries))) dispatch('close');
        } finally {
            busy = false;
        }
    }
</script>

<ActionPage
    icon="diversity_3"
    title={$_('support.beneficiariesTitle', { default: 'How your sales are shared' })}
    on:close={() => dispatch('close')}
>
    <div class="settings-section share-list">
        <!-- A distribution needs something to distribute. With only your own row
             the bar is one segment at 100%: a full-width block of colour beside
             nothing, which reads as a rendering artefact rather than as a share.
             The section behind this page applies the same rule. -->
        {#if rows.length > 1}
            <div
                class="share-bar"
                role="img"
                aria-label={$_('support.sharesBar', { default: 'Distribution of your support shares' })}
            >
                {#each rows as row (row.member)}
                    <div
                        class="share-seg"
                        style={`width: ${row.share * 100}%; background: hsl(${hueOf(row.member)}, 62%, 52%);`}
                        title={formatPercentage(row.share * 100, 1)}
                    ></div>
                {/each}
            </div>
        {/if}

        {#each rows as row, i (row.member)}
            <!-- No slider until there is something to divide. The share bar above
                 is hidden for the same reason: with your own row alone the answer
                 is 100% and a control that can only hold one value is not one —
                 dragged, it snaps back, which reads as a broken widget rather than
                 as a rule. -->
            <div class="slider-row" class:self={row.member === me} class:no-track={rows.length < 2}>
                <span class="swatch" style={`background: hsl(${hueOf(row.member)}, 62%, 52%);`}></span>
                <span class="slider-name">
                    <MemberChip memberId={row.member} size={22} detail={row.member === me ? $_('community.you', { default: 'you' }) : ''} />
                </span>
                {#if rows.length > 1}
                    <div class="slider-track">
                        <Slider
                            bind:value={row.share}
                            min={0}
                            max={1}
                            step={0.0001}
                            on:SMUISliderInput={() => onSlider(i)}
                            on:SMUISliderChange={() => onSlider(i)}
                        />
                    </div>
                {/if}
                <span class="slider-pct">{formatNumber(row.share * 100, 1)}%</span>
                <span class="row-action">
                    {#if row.member === me}
                        <span class="keep-slot" title={$_('support.selfPill', { default: 'you keep' })}>
                            <i class="material-icons self-icon" aria-hidden="true">person</i>
                        </span>
                    {:else}
                        <IconButton
                            class="material-icons"
                            aria-label={$_('common.remove', { default: 'Remove' })}
                            title={$_('common.remove', { default: 'Remove' })}
                            onclick={() => removeRow(i)}
                        >
                            delete
                        </IconButton>
                    {/if}
                </span>
            </div>
        {/each}
    </div>

    <div class="form-stack settings-section">
        <!-- A scan adds the row on its own: pointing a camera at one person
             and having it decode IS the choice, so a second tap on the button
             beside it asks the member to confirm something they just did. -->
        <AddressInput
            bind:this={addressField}
            bind:value={newMember}
            on:scanned={(e) => addRow(e.detail)}
            label={$_('support.beneficiary', { default: "Beneficiary's address" })}
            exclude={me === null ? rows.map((r) => r.member) : [me, ...rows.map((r) => r.member)]}
        />
        <div class="button-stack">
        <Button variant="outlined" disabled={newMember === null} onclick={() => addRow()}>
            <Label>{$_('support.addRow', { default: 'Add beneficiary' })}</Label>
        </Button>
        </div>
    </div>

    <BondNotice plan={tx.listBeneficiaries(me ?? 0, [])} />

    <div class="button-stack">
        <Button variant="raised" disabled={busy} onclick={save}><Label>{$_('common.save', { default: 'Save' })}</Label></Button>
        <Button variant="outlined" disabled={busy} onclick={() => dispatch('close')}>
            <Label>{$_('common.cancel', { default: 'Cancel' })}</Label>
        </Button>
    </div>
    <p class="note">
        {$_('support.weightsNote', {
            default:
                'Shares always total 100% — raising one lowers the others. Your own share is what you keep; the others are paid their share of every sale once your debts falling due soon are paid. At 0% for you, everything after those debts goes to your circle.',
        })}
    </p>
</ActionPage>

<style>
    .share-list {
        display: flex;
        flex-direction: column;
        gap: 12px;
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
    }
    /* **A grid, because flex wraps in DOM ORDER and the track is third of
       five.** Measured on a 408 px handset: swatch 12 + name 131 + track 201
       and their gaps fill 365 of the row's 376, so the percentage and the
       action were pushed onto a second line and left sitting under the name,
       detached from the row they describe. Making the cells shrinkable did not
       fix it — flex fills the first line and evicts whatever comes last, which
       is exactly the two things the row exists to show.

       A grid puts each cell where it belongs at either width: on a narrow
       screen the identity, the number and the action share one line and the
       TRACK takes the line below, and above 720 px all five sit in a row. */
    .slider-row {
        display: grid;
        grid-template-columns: auto minmax(0, 1fr) auto auto;
        grid-template-areas:
            'swatch name pct action'
            'track track track track';
        align-items: center;
        column-gap: 10px;
        row-gap: 2px;
    }
    /* One beneficiary: there is no track to place. */
    .slider-row.no-track {
        grid-template-areas: 'swatch name pct action';
    }
    @media (min-width: 720px) {
        .slider-row {
            grid-template-columns: auto minmax(120px, 1fr) minmax(160px, 2fr) auto auto;
            grid-template-areas: 'swatch name track pct action';
        }
        .slider-row.no-track {
            grid-template-areas: 'swatch name . pct action';
        }
    }
    .slider-row.self {
        border-left: 3px solid #1565c0;
        padding-left: 8px;
        border-radius: 4px;
    }
    .swatch {
        grid-area: swatch;
    }
    .slider-name {
        grid-area: name;
        min-width: 0;
        display: inline-flex;
        overflow: hidden;
    }
    .slider-track {
        grid-area: track;
        min-width: 0;
    }
    .slider-pct {
        grid-area: pct;
        min-width: 52px;
        text-align: right;
        font-variant-numeric: tabular-nums;
        font-weight: 600;
    }
    .row-action {
        grid-area: action;
        display: inline-flex;
        justify-content: center;
    }
    .keep-slot {
        width: 48px;
        display: inline-flex;
        justify-content: center;
    }
    .self-icon {
        color: #1565c0;
        font-size: 20px;
    }
    :global(.dark-theme) .self-icon {
        color: #64b5f6;
    }
    .note {
        margin: 0;
        font-size: 0.82rem;
        color: var(--mdc-theme-text-secondary-on-surface, #888);
    }
</style>
