<script lang="ts">
    /**
     * **The corridor votes**: open a corridor to another community, close one,
     * move one to the chain that recovered its partner, set the rate one pays
     * at, or switch whether this community forwards onward through it. Each
     * builds the proposal's kind for `Governance` to submit.
     *
     * Opening and moving record the partner's validator set and its unit in
     * state, because whether the partner's evidence counts, and what one of its
     * units is, are rules every replica computes alike. Both are read from
     * every node the member gives (that community's network code, or its
     * nodes' addresses: `/network/validators`, `/corridor/unit` at each) and
     * believed as the set those answers name vouches for, at the smallest
     * height its validators holding more than a third of its power attested
     * (`corridor.ts::vouchedPartner`), so no node can record an absurd height
     * no update could pass. They are shown, the set as its fingerprint
     * recomputed here and not read off a node, the unit as its `v_base`, to be
     * checked against what that community publishes, out of band, as a network
     * code is checked: a node that serves a set of its own keys vouches for it,
     * and the fingerprint is what tells it apart. The proposal then carries
     * what was shown.
     *
     * **A rate moves one step a vote** (`corridor.ts::rateStepHolds`): within a
     * factor of two of the rate in force, which the form says before anything
     * is signed, and nothing is proposed outside it; and once a cooldown per
     * corridor, which this app cannot see the start of, so it says the ledger
     * refuses a vote inside one.
     *
     * **Forwarding is a dial on the corridor** (`Corridor.forwarding`): an
     * opening and a repointing set it in the same vote, and a switch at more
     * than the half flips it on an open corridor. Off at an opening; a repointing and a
     * switch start from the dial in force (kept, and flipped) until the member
     * changes it. Explained once, beside the switch.
     */
    import { _ } from 'svelte-i18n';
    import Button, { Label } from '@smui/button';
    import Checkbox from '@smui/checkbox';
    import FormField from '@smui/form-field';
    import Textfield from '@smui/textfield';

    import Explain from '../../components/Explain.svelte';
    import NumericInput from '../../common/NumericInput.svelte';
    import { corridorsList, networkView, paramsView } from '../../lib/node';
    import * as api from '../../lib/api';
    import {
        groupedFingerprint,
        rateDecimals,
        rateFromUnits,
        rateStepHolds,
        rateStepRange,
        rateUnits,
        unitMajor,
        vouchedPartner,
        type PartnerRead,
    } from '../../lib/corridor';
    import { parseNetworkCode } from '../../lib/networks';
    import { formatNumber, parseNumber } from '../../common/functions';

    export let mode: 'open' | 'close' | 'repoint' | 'rate' | 'forwards';
    /** The kind this form builds, or null while it is not whole. */
    export let kind: Record<string, unknown> | null = null;

    let chainId = '';
    let newChainId = '';
    let url = '';
    let read_: PartnerRead | null = null;
    /** The partner's unit, its `v_base` in its own minor units, read with the set. */
    let unit_: number | null = null;
    let readFrom = '';
    let status: 'idle' | 'reading' | 'failed' = 'idle';
    /** Why the last read believed nothing (`corridor.ts::PartnerReading`). */
    let why: 'unanswered' | 'unvouched' | 'split' = 'unanswered';
    let rateStr = '';
    /** Whether the vote leaves this community forwarding onward to the partner. */
    let forwarding = false;
    let lastAutoForwarding = false;

    // What was read of one node is not read of another: a reading counts for the URL it came from.
    $: reading = read_ !== null && readFrom === url.trim() ? read_ : null;
    $: unitRead = reading !== null ? unit_ : null;
    $: open = ($corridorsList ?? []).filter((c) => c.status === 'open');
    $: ours = $networkView?.chain_id ?? '';
    // The chain a reading must answer as: the one typed to open, the new one to move.
    $: wanted = (mode === 'repoint' ? newChainId : chainId).trim();
    $: answeredOther = reading !== null && wanted !== '' && reading.chainId !== wanted;
    $: exists = mode === 'open' && wanted !== '' && ($corridorsList ?? []).some((c) => c.partner === wanted);
    $: self = wanted !== '' && wanted === ours;

    // **The rate vote**: the corridor chosen, the rate in force on it, and the
    // one typed as "1 <partner> unit = x units here".
    $: inForce = open.find((c) => c.partner === chainId)?.rate_ppb ?? null;
    $: typedRate = rateStr.trim() === '' ? null : rateFromUnits(parseNumber(rateStr));
    $: rateRefused = mode === 'rate' && inForce !== null && rateStr.trim() !== '' && (typedRate === null || !rateStepHolds(inForce, typedRate));
    $: stepRange = inForce !== null ? rateStepRange(inForce) : null;
    $: cooldownDays = $paramsView?.gov_cooldown_epochs ?? null;

    // **The dial in force on the corridor chosen**, which a repointing keeps
    // and a switch flips unless the member says otherwise; an opening starts
    // off.
    $: dialNow = open.find((c) => c.partner === chainId)?.forwarding ?? null;
    $: autoForwarding = mode === 'repoint' ? dialNow === true : mode === 'forwards' ? dialNow !== true : false;
    $: {
        if (forwarding === lastAutoForwarding) forwarding = autoForwarding;
        lastAutoForwarding = autoForwarding;
    }

    $: kind = build(mode, chainId.trim(), newChainId.trim(), reading, unitRead, answeredOther, exists, self, typedRate, rateRefused, forwarding);

    function build(
        m: typeof mode,
        from: string,
        to: string,
        r: PartnerRead | null,
        unit: number | null,
        mismatch: boolean,
        already: boolean,
        itself: boolean,
        rate: number | null,
        refused: boolean,
        fwd: boolean,
    ): Record<string, unknown> | null {
        if (m === 'close') return from === '' ? null : api.proposalKinds.closeCorridor(from);
        if (m === 'rate') return from === '' || rate === null || refused ? null : api.proposalKinds.corridorRate(from, rate);
        if (m === 'forwards') return from === '' ? null : api.proposalKinds.corridorForwards(from, fwd);
        if (r === null || unit === null || mismatch || already || itself) return null;
        if (m === 'open') return from === '' ? null : api.proposalKinds.openCorridor(from, r.set, r.height, unit, fwd);
        return from === '' || to === '' ? null : api.proposalKinds.repointCorridor(from, to, r.set, r.height, unit, fwd);
    }

    /** At most as many nodes as a network code names. */
    const MAX_NODES = 8;

    function base(raw: string): string | null {
        const u = raw.trim().replace(/\/+$/, '');
        return /^https?:\/\/[^\s/]+$/i.test(u) ? u : null;
    }

    /**
     * The nodes a reading asks: the ones that community's network code names,
     * or the addresses typed, each a node URL; null for anything else.
     */
    function nodesOf(raw: string): string[] | null {
        const code = parseNetworkCode(raw);
        const typed = code ? code.nodes : raw.split(/[\s,]+/).filter((u) => u !== '');
        const nodes = typed.map(base);
        if (nodes.length === 0 || nodes.length > MAX_NODES || nodes.some((n) => n === null)) return null;
        return [...new Set(nodes as string[])];
    }

    async function read() {
        const nodes = nodesOf(url);
        if (nodes === null) {
            status = 'failed';
            why = 'unanswered';
            return;
        }
        status = 'reading';
        read_ = null;
        unit_ = null;
        // Every node, the set and the unit at each; a node that does not
        // answer is left out, and what is believed is what the set its
        // answers name vouches for.
        const answers = async (path: string) =>
            (await Promise.allSettled(nodes.map((n) => api.partnerAnswer(n, path))))
                .filter((r): r is PromiseFulfilledResult<api.PartnerAnswer> => r.status === 'fulfilled')
                .map((r) => r.value);
        const [sets, units] = await Promise.all([answers('/network/validators'), answers('/corridor/unit')]);
        const reading = vouchedPartner(sets, units);
        readFrom = url.trim();
        if (reading.ok) {
            read_ = reading.read;
            unit_ = reading.unit;
            status = 'idle';
        } else {
            why = reading.why;
            status = 'failed';
        }
    }
</script>

<div class="corridor-form">
    {#if mode === 'open'}
        <Textfield
            label={$_('corridor.partnerChain', { default: "The other community's chain id" })}
            bind:value={chainId}
            input$spellcheck="false"
            input$autocapitalize="off"
        />
    {:else}
        <label class="pick">
            <span class="k">{$_('corridor.whichCorridor', { default: 'Corridor' })}</span>
            <select bind:value={chainId}>
                <option value="">{$_('corridor.choose', { default: 'Choose a corridor' })}</option>
                {#each open as c (c.partner)}
                    <option value={c.partner}>{c.partner}</option>
                {/each}
            </select>
        </label>
        {#if open.length === 0}
            <p class="note">{$_('corridor.noneOpen', { default: 'This community has no open corridor.' })}</p>
        {/if}
    {/if}

    {#if mode === 'rate' && chainId !== ''}
        {#if inForce !== null}
            <p class="note">
                {$_('corridor.rateInForce', {
                    values: { chain: chainId, units: formatNumber(rateUnits(inForce), rateDecimals(inForce)) },
                    default: `Rate in force: 1 ${chainId} unit = ${formatNumber(rateUnits(inForce), rateDecimals(inForce))} units here.`,
                })}
                {#if stepRange}
                    {$_('corridor.rateStep', {
                        values: { low: formatNumber(stepRange.low, rateDecimals(inForce)), high: formatNumber(stepRange.high, rateDecimals(inForce)) },
                        default: `One vote moves it to between ${formatNumber(stepRange.low, rateDecimals(inForce))} and ${formatNumber(stepRange.high, rateDecimals(inForce))}.`,
                    })}
                {/if}
            </p>
        {/if}
        <NumericInput
            decimals={9}
            bind:value={rateStr}
            label={$_('corridor.rateLabel', { values: { chain: chainId }, default: `Units here for 1 ${chainId} unit` })}
        />
        {#if rateRefused}
            <p class="note warn">
                {$_('corridor.rateOutside', {
                    default: 'That is more than one step from the rate in force, or outside its range: the ledger refuses it, so nothing is proposed.',
                })}
            </p>
        {/if}
        {#if cooldownDays !== null}
            <p class="note">
                {$_('corridor.rateCooldown', {
                    values: { days: cooldownDays },
                    default: `A corridor's rate moves once every ${cooldownDays} days at most, and this app cannot see when this one last moved: if it moved more recently, the ledger refuses this vote.`,
                })}
            </p>
        {/if}
    {/if}

    {#if mode === 'forwards' && chainId !== '' && dialNow !== null}
        <p class="note">
            {dialNow
                ? $_('corridor.forwardingNowOn', { values: { chain: chainId }, default: `This community forwards payments onward to ${chainId} now.` })
                : $_('corridor.forwardingNowOff', { values: { chain: chainId }, default: `This community does not forward payments onward to ${chainId} now.` })}
        </p>
    {/if}

    {#if mode === 'repoint'}
        <Textfield
            label={$_('corridor.newChain', { default: 'The chain id it moves to' })}
            bind:value={newChainId}
            input$spellcheck="false"
            input$autocapitalize="off"
        />
    {/if}

    {#if mode === 'open' || mode === 'repoint'}
        <Textfield
            label={$_('corridor.partnerNode', { default: "That community's network code, or its nodes' addresses (http://host:port, separated by spaces)" })}
            bind:value={url}
            input$spellcheck="false"
            input$autocapitalize="off"
        />
        <div class="button-stack">
            <Button variant="outlined" disabled={status === 'reading' || nodesOf(url) === null} onclick={read}>
                <Label>{$_('corridor.readSet', { default: 'Read its validators' })}</Label>
            </Button>
        </div>
        {#if status === 'failed'}
            <p class="note warn">
                {#if why === 'unvouched'}
                    {$_('corridor.readUnvouched', {
                        default:
                            "The answers signed by validators of the set they name hold no more than a third of its power, so nothing is proposed. Give more of that community's nodes.",
                    })}
                {:else if why === 'split'}
                    {$_('corridor.readSplit', {
                        default: 'Those nodes serve different validator sets, so nothing is proposed. Give the nodes that community publishes.',
                    })}
                {:else}
                    {$_('corridor.readFailed', { default: 'No node answered with a validator set signed by a validator of that set.' })}
                {/if}
            </p>
        {/if}
        {#if reading}
            <div class="reading">
                <span class="k">{$_('corridor.fingerprint', { default: 'Validator set fingerprint' })}</span>
                <code>{groupedFingerprint(reading.fingerprint)}</code>
                <span class="meta">
                    {$_('corridor.readMeta', {
                        values: { chain: reading.chainId, n: reading.set.length, height: reading.height },
                        default: `${reading.chainId} · ${reading.set.length} validators · attested at height ${reading.height}`,
                    })}
                </span>
                {#if unitRead !== null}
                    <span class="k">{$_('corridor.unitTitle', { default: 'Its unit (v_base)' })}</span>
                    <code>{formatNumber(unitMajor(unitRead), 2)}</code>
                {:else}
                    <p class="note warn">
                        {$_('corridor.unitFailed', {
                            default: "No unit was signed by validators holding more than a third of that set's power, so nothing is proposed.",
                        })}
                    </p>
                {/if}
            </div>
            <Explain
                term="validator"
                tone="notice"
                icon="fingerprint"
                summary={$_('corridor.checkSummary', {
                    default: 'Check this fingerprint and this unit against what that community publishes, outside this app.',
                })}
            >
                {$_('corridor.checkBody', {
                    default:
                        'The vote records this set and this unit, and what the other community attests counts here only if validators holding more than a third of its power signed it. A node that lied about either would lie to the vote, so both are compared with what that community publishes, as a network code is.',
                })}
            </Explain>
            {#if answeredOther}
                <p class="note warn">
                    {$_('corridor.answeredOther', {
                        values: { chain: reading.chainId, wanted },
                        default: `Its nodes answered as ${reading.chainId}, not ${wanted}, so nothing is proposed.`,
                    })}
                </p>
            {/if}
        {/if}
        {#if exists}
            <p class="note warn">
                {$_('corridor.exists', { default: 'This community already has a corridor to that chain.' })}
            </p>
        {:else if self}
            <p class="note warn">{$_('corridor.itself', { default: 'A corridor leads to another community, not to this one.' })}</p>
        {/if}
    {/if}

    {#if mode === 'open' || mode === 'repoint' || mode === 'forwards'}
        <FormField>
            <Checkbox bind:checked={forwarding} />
            {#snippet label()}
                <span>{$_('corridor.forwardingLabel', { default: 'Forwards payments onward to this community' })}</span>
            {/snippet}
        </FormField>
        <Explain
            tone="plain"
            icon="alt_route"
            summary={$_('corridor.forwardingSummary', { default: "Forwarding carries other communities' payments on to this one." })}
        >
            {$_('corridor.forwardingBody', {
                default:
                    "With it on, a payment a member of another community sends through this ledger, on its way to the community at the other end of this corridor, goes on through it: the corridor it came in on pays this one, on the standing this community's own members gave it, and nobody here signs it or charges for it. With it off, such a payment is refused after its wait and refunded to its sender.",
            })}
        </Explain>
    {/if}
</div>

<style>
    .corridor-form {
        display: flex;
        flex-direction: column;
        gap: 10px;
    }
    .pick {
        display: flex;
        flex-direction: column;
        gap: 4px;
    }
    .pick select {
        padding: 10px 12px;
        border: 1px solid var(--mdc-theme-text-hint-on-background, #e0e0e0);
        border-radius: 4px;
        background: var(--mdc-theme-surface, #fff);
        color: var(--mdc-theme-on-surface);
        font-size: 1rem;
        font-family: inherit;
    }
    :global(.dark-theme) .pick select {
        background: #2a2a2a;
        border-color: rgba(255, 255, 255, 0.2);
        color: #fff;
    }
    .k {
        font-size: 0.8rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .reading {
        display: flex;
        flex-direction: column;
        gap: 4px;
    }
    .reading code {
        overflow-wrap: anywhere;
        font-size: 0.85rem;
    }
    .meta {
        font-size: 0.8rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .note {
        margin: 0;
        font-size: 0.85rem;
        line-height: 1.4;
    }
    .note.warn {
        color: var(--mdc-theme-error, #d32f2f);
    }
</style>
