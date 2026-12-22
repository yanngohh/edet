<script lang="ts">
    /**
     * **Purchases both parties signed while no node answered**, on whichever
     * side this device signed (`lib/cosigned.ts`): each shows how this device
     * expected it to be paid when it was signed (`ExpectedSplit`, on the
     * buyer's pass), the day it must reach the ledger by, and once sent, how
     * the ledger read it then (`sentSplit`). This device sends each once a
     * node answers (`lib/submit.ts::sendWaiting`) and it leaves the list once
     * the ledger books it. One the ledger turned away for a while (a seller's
     * bond budget) says so and is sent again. Refused, or with its window
     * closed before it was sent, it stays, marked, until the member dismisses
     * it: nothing here is dropped unseen; what it was expected to book is no
     * longer shown on it, since nothing sent now would book it.
     *
     * Offline the day is read off the clock and the last epoch read, so it is
     * an estimate, and the list says so once, above the items.
     */
    import { _ } from 'svelte-i18n';
    import Button, { Label } from '@smui/button';

    import Explain from './Explain.svelte';
    import QrCodeDisplay from './QrCodeDisplay.svelte';
    import { dropWaiting, paidAtOnce, waitingPurchases, type WaitingPurchase } from '../lib/cosigned';
    import { expectedPhrase } from '../lib/offer';
    import { ENVELOPE_REPLAY, paidAtOncePhrase, rejectionMessage } from '../lib/submit';
    import { offline } from '../lib/offline';
    import { addressOf, copyText, corridorOf, memberName, shortAddress } from '../lib/display';
    import { namedAddress } from '../lib/named';
    import { nicknames } from '../lib/names';
    import { epochDate } from '../lib/epoch';
    import { partyKeyHex, partyMember, type Party } from '../lib/api';
    import { formatNumber } from '../common/functions';
    import { errorStore } from '../common/errorStore';

    let shown: string | null = null;

    /** A member's name, as every screen gives it (`lib/display.ts`); and
     *  where the list read does not hold the account — seated after it was
     *  read, as the other party to a purchase signed offline may be — the
     *  address the validators named for it, which is how the purchase was
     *  signed in the first place. */
    $: nameOf = (p: Party): string => {
        const id = partyMember(p);
        if (id === null) return `${(partyKeyHex(p) ?? '').slice(0, 8)}…`;
        const named = $addressOf(id) === null && !$nicknames[id] && $corridorOf(id) === null ? $namedAddress(id) : null;
        return (named !== null ? shortAddress(named) : null) ?? $memberName(id);
    };

    function line(w: WaitingPurchase): string {
        const values = { amount: formatNumber(w.amount), name: nameOf(w.counterparty) };
        return w.role === 'buyer'
            ? $_('cosigned.buying', { values, default: `Buying ${values.amount} from ${values.name}` })
            : $_('cosigned.selling', { values, default: `Selling ${values.amount} to ${values.name}` });
    }

    /** How it was expected to be paid, in one line, or null where it carries
     *  no offline terms, or where the ledger refused it or its window closed:
     *  what it was expected to book "if it reaches the ledger by" a day is
     *  then no longer anything it can book. */
    function expectedLine(w: WaitingPurchase): string | null {
        if (w.refused !== undefined || w.expired) return null;
        return w.expected ? expectedPhrase(w.expected, w.role, nameOf(w.counterparty), $_, $epochDate) : null;
    }
    /** What the dry run it was sent with paid at once, or null where the cover and the IOU carry all of it. */
    function paidLine(w: WaitingPurchase): string | null {
        return w.sentSplit ? paidAtOncePhrase(w.role, paidAtOnce(w.amount, w.sentSplit.covered, w.sentSplit.iou), nameOf(w.counterparty), $_) : null;
    }

    async function copy(w: WaitingPurchase) {
        if (await copyText(w.code)) {
            errorStore.pushError($_('common.copied', { default: 'Copied to clipboard' }), 'warning');
        }
    }
</script>

{#if $waitingPurchases.length > 0}
    <div class="waiting">
        <h3 class="section-title">{$_('cosigned.title', { default: 'Waiting for the ledger' })}</h3>
        <Explain
            term="iou"
            summary={$offline
                ? $_('cosigned.summaryOffline', {
                      default: 'Signed by both of you while no node answered. The dates are estimates until a node answers.',
                  })
                : $_('cosigned.summary', { default: 'Signed by both of you while no node answered.' })}
        >
            {$_('cosigned.intro', {
                default:
                    "Each shows how it was expected to be paid when it was signed: covered as far as the buyer's pass reaches if it reaches the ledger within the pass's cover window, and an IOU past that. Whichever of you reaches a node first sends it, and the ledger records it once; this device sends it by itself as soon as a node answers, and says how the ledger books it. Once it is booked it shows in your history.",
            })}
        </Explain>
        <div class="list">
            {#each $waitingPurchases as w (w.digestHex)}
                <div class="item" class:closed={w.refused !== undefined || w.expired}>
                    <span class="line">{line(w)}</span>
                    {#if expectedLine(w) !== null}
                        <span class="state">{expectedLine(w)}</span>
                    {/if}
                    {#if w.sentSplit}
                        <span class="state">
                            {$_('cosigned.sentLine', {
                                values: { covered: formatNumber(w.sentSplit.covered), iou: formatNumber(w.sentSplit.iou) },
                                default: `As the ledger read it when it was sent: ${formatNumber(w.sentSplit.covered)} covered by the community, ${formatNumber(w.sentSplit.iou)} as an IOU.`,
                            })}
                            {paidLine(w) ?? ''}
                        </span>
                    {/if}
                    {#if w.later !== undefined && w.refused === undefined && !w.expired}
                        <span class="state">
                            {$_('cosigned.laterLine', {
                                values: { reason: rejectionMessage(w.later) },
                                default: `Not taken yet: ${rejectionMessage(w.later)} This device sends it again by itself.`,
                            })}
                        </span>
                    {/if}
                    {#if w.refused === ENVELOPE_REPLAY}
                        <span class="state">
                            {$_('cosigned.replayed', {
                                default: 'It reached the ledger before, sent from the other device: your history shows whether it was booked.',
                            })}
                        </span>
                    {:else if w.refused !== undefined}
                        <span class="state bad">
                            {$_('cosigned.refusedLine', {
                                values: { reason: rejectionMessage(w.refused) },
                                default: `The ledger refused it: ${rejectionMessage(w.refused)}`,
                            })}
                        </span>
                    {:else if w.expired}
                        <span class="state bad">
                            {$_('cosigned.expiredLine', {
                                values: { date: $epochDate(w.notAfterEpoch) },
                                default: `Not sent by ${$epochDate(w.notAfterEpoch)}: if it is not in your history, the ledger will not record it now.`,
                            })}
                        </span>
                    {:else}
                        <span class="state">
                            {$_('cosigned.sendBy', {
                                values: { date: $epochDate(w.notAfterEpoch) },
                                default: `To be sent by ${$epochDate(w.notAfterEpoch)}`,
                            })}
                        </span>
                    {/if}
                    <div class="button-stack">
                        {#if w.refused === undefined && !w.expired}
                            <Button variant="raised" onclick={() => (shown = shown === w.digestHex ? null : w.digestHex)}>
                                <Label>
                                    {shown === w.digestHex
                                        ? $_('offers.hideCode', { default: 'Hide code' })
                                        : $_('offers.showCode', { default: 'Show code' })}
                                </Label>
                            </Button>
                            <Button variant="outlined" onclick={() => copy(w)}>
                                <Label>{$_('offers.copy', { default: 'Copy as text' })}</Label>
                            </Button>
                        {:else}
                            <Button variant="outlined" onclick={() => dropWaiting(w.digestHex)}>
                                <Label>{$_('cosigned.dismiss', { default: 'Dismiss' })}</Label>
                            </Button>
                        {/if}
                    </div>
                    {#if shown === w.digestHex}
                        <div class="code">
                            <QrCodeDisplay value={w.code} size={240} level="L" />
                        </div>
                    {/if}
                </div>
            {/each}
        </div>
    </div>
{/if}

<style>
    .waiting {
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
    .item {
        border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
        border-left: 4px solid var(--mdc-theme-primary);
        border-radius: 8px;
        padding: 12px 16px;
        background: var(--mdc-theme-surface, #fff);
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .item.closed {
        border-left-color: var(--mdc-theme-error, #d32f2f);
    }
    :global(.dark-theme) .item {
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
    .state.bad {
        color: var(--mdc-theme-error, #d32f2f);
    }
    .code {
        display: flex;
        justify-content: center;
        padding: 8px 0;
    }
</style>
