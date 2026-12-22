<script lang="ts">
    /**
     * The codes this device has signed and may still have to show: a
     * purchase the seller has not scanned yet. Kept until its window closes
     * or the holder forgets it, since the node never sees it and cannot say
     * whether it was used.
     *
     * **A seller who signed one while no node answered shows it back** as a
     * signed code (`lib/cosigned.ts`); taken in here, it becomes a purchase
     * this device can send too, and moves to the ones waiting for the ledger
     * (`WaitingForLedger.svelte`).
     *
     * **One signed while no node answered says how it is expected to be
     * paid** under its line (`offer.ts::expectedPhrase`): the cover rests on
     * the pass and ends with its cover window, days before the code itself
     * stops being valid, so "valid until" alone read as "covered until".
     */
    import { _ } from 'svelte-i18n';
    import Explain from './Explain.svelte';
    import Button, { Label } from '@smui/button';
    import Textfield from '@smui/textfield';

    import QrCodeDisplay from './QrCodeDisplay.svelte';
    import QrScanner from './QrScanner.svelte';
    import ScanIconButton from './ScanIconButton.svelte';
    import { takeSignedOffer } from '../lib/submit';
    import { expectedPhrase, forgetOffer, myOffers, pruneOffers, type OpenOffer } from '../lib/offer';
    import { networkView } from '../lib/node';
    import { copyText, memberName } from '../lib/display';
    import { epochDate } from '../lib/epoch';
    import { partyKeyHex, partyMember, type Party } from '../lib/api';
    import { formatNumber } from '../common/functions';
    import { errorStore } from '../common/errorStore';

    /** Whether to explain the list; off where the screen around it already does. */
    export let intro = true;

    let shown: string | null = null;
    /** The seller's signed code, pasted or scanned. */
    let signedText = '';
    let scanning = false;

    function take(raw: string) {
        if (takeSignedOffer(raw, nameOf)) signedText = '';
    }

    $: epoch = $networkView?.epoch ?? 0;
    $: if (epoch > 0) pruneOffers(epoch);
    $: nameOf = (p: Party): string => {
        const id = partyMember(p);
        return id !== null ? $memberName(id) : `${(partyKeyHex(p) ?? '').slice(0, 8)}…`;
    };
    $: sellerOf = (o: OpenOffer): string => nameOf(o.seller);

    async function copy(o: OpenOffer) {
        if (await copyText(o.payload)) {
            errorStore.pushError($_('common.copied', { default: 'Copied to clipboard' }), 'warning');
        }
    }
</script>

{#if $myOffers.length > 0}
    <div class="open-offers">
        <h3 class="section-title">{$_('offers.openTitle', { default: 'Codes you have shown' })}</h3>
        {#if intro}
            <Explain summary={$_('offers.openSummary', { default: 'Purchases you signed that wait for the seller.' })}>
                {$_('offers.openIntro', {
                    default:
                        'One sent to their app needs nothing more; show the code only if they cannot see it. Once they sign it and it reaches the ledger, the trade appears in your history. If they show you their signed code back, take it in below.',
                })}
            </Explain>
        {/if}
        <div class="list">
            {#each $myOffers as o (o.payload)}
                <div class="offer">
                    <span class="line">
                        {#if o.sent}
                            {$_('offers.openLineSent', {
                                values: {
                                    amount: formatNumber(o.amount),
                                    seller: sellerOf(o),
                                    date: $epochDate(o.notAfterEpoch),
                                },
                                default: `Buying ${formatNumber(o.amount)} from ${sellerOf(o)} — sent to their app, valid until ${$epochDate(o.notAfterEpoch)}`,
                            })}
                        {:else}
                            {$_('offers.openLine', {
                                values: {
                                    amount: formatNumber(o.amount),
                                    seller: sellerOf(o),
                                    date: $epochDate(o.notAfterEpoch),
                                },
                                default: `Buying ${formatNumber(o.amount)} from ${sellerOf(o)} — valid until ${$epochDate(o.notAfterEpoch)}`,
                            })}
                        {/if}
                    </span>
                    {#if o.expected}
                        <!-- Signed with no node answering: the cover rests on the pass and ends before the code does. -->
                        <span class="state">{expectedPhrase(o.expected, 'buyer', sellerOf(o), $_, $epochDate)}</span>
                    {/if}
                    <div class="button-stack">
                        <Button variant="raised" onclick={() => (shown = shown === o.payload ? null : o.payload)}>
                            <Label>
                                {shown === o.payload
                                    ? $_('offers.hideCode', { default: 'Hide code' })
                                    : $_('offers.showCode', { default: 'Show code' })}
                            </Label>
                        </Button>
                        <Button variant="outlined" onclick={() => copy(o)}>
                            <Label>{$_('offers.copy', { default: 'Copy as text' })}</Label>
                        </Button>
                        <Button variant="outlined" onclick={() => forgetOffer(o.payload)}>
                            <Label>{$_('offers.forget', { default: 'Forget' })}</Label>
                        </Button>
                    </div>
                    {#if shown === o.payload}
                        <div class="code">
                            <QrCodeDisplay value={o.payload} size={240} level="L" />
                        </div>
                    {/if}
                    <Explain
                        tone="notice"
                        summary={$_('offers.forgetSummary', { default: 'Forgetting removes it from this device only.' })}
                    >
                        {$_('offers.forgetNote', {
                            default: 'A seller who already has the code can complete it until it expires.',
                        })}
                    </Explain>
                </div>
            {/each}
        </div>
        <div class="signed">
            <div class="code-row">
                <Textfield
                    label={$_('offers.signedLabel', { default: 'Their signed code' })}
                    bind:value={signedText}
                    style="flex: 1; min-width: 0;"
                    input$spellcheck="false"
                    input$autocapitalize="off"
                />
                <ScanIconButton
                    label={$_('offers.scanSigned', { default: 'Scan their signed code' })}
                    on:click={() => (scanning = true)}
                />
            </div>
            {#if signedText.trim()}
                <div class="button-stack">
                    <Button variant="raised" onclick={() => take(signedText)}>
                        <Label>{$_('offers.add', { default: 'Add' })}</Label>
                    </Button>
                </div>
            {/if}
        </div>
    </div>
{/if}

{#if scanning}
    <QrScanner
        title={$_('offers.scanSigned', { default: 'Scan their signed code' })}
        on:scanned={(e) => {
            scanning = false;
            take(e.detail);
        }}
        on:close={() => (scanning = false)}
    />
{/if}

<style>
    .open-offers {
        display: flex;
        flex-direction: column;
        gap: 10px;
    }
    .section-title {
        color: var(--mdc-theme-primary);
        border-bottom: 2px solid var(--mdc-theme-primary);
        padding-bottom: 8px;
        margin: 8px 0 0;
        font-weight: 500;
    }
    .list {
        display: flex;
        flex-direction: column;
        gap: 10px;
    }
    .offer {
        border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
        border-left: 4px solid var(--mdc-theme-primary);
        border-radius: 8px;
        padding: 12px 16px;
        background: var(--mdc-theme-surface, #fff);
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    :global(.dark-theme) .offer {
        background: #1e1e1e;
        border-top-color: rgba(255, 255, 255, 0.1);
        border-right-color: rgba(255, 255, 255, 0.1);
        border-bottom-color: rgba(255, 255, 255, 0.1);
    }
    .line {
        font-weight: 600;
    }
    .state {
        font-size: 0.9rem;
    }
    .signed {
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .code-row {
        display: flex;
        align-items: flex-end;
        gap: 2px;
    }
    .code {
        display: flex;
        justify-content: center;
        padding: 8px 0;
    }
</style>
