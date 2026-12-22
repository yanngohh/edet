<script lang="ts">
    /**
     * **How one purchase is paid, part by part**, before anybody signs it:
     * what nets against the seller's IOUs to the buyer, what the buyer's
     * balance pays, what the community covers — the buyer's new debt to the
     * community — and what is left as an IOU the seller holds alone
     * (`lib/trade.ts::paymentLine`, which says which figures are exact).
     *
     * Told from the side the reader is on. The buyer reads their own balance
     * and capacity, so every part is the figure itself. The seller reads a row
     * that carries no balance and a capacity rounded up where amounts are
     * sealed, so the cover is "up to" and the IOU "at most" — the most they
     * could be left carrying, which is the figure a seller decides on.
     *
     * A first purchase on a member's invitation is covered on the SELLER's
     * standing (`line.guaranteed`): the seller reads the figure off what they
     * may confer, and the buyer, who cannot read it, is told whose standing
     * it is rather than promised an IOU nobody covers. The seller is shown
     * what it sold over the last term beside it, and warned where it would
     * stand behind more than that (`sales`): an inviter should stand behind no
     * more than a term of its own sales. A first purchase a member stands
     * behind because it bought from the buyer (`line.stoodBy`) is told the
     * same way, naming that member (`stoodName`) and what it covers at most.
     *
     * The buyer owes the community the cover and nothing beside it, and the
     * seller is paid it whole, so every line is the price as it is split.
     *
     * **What the seller is paid pays its own debts first**, earliest due
     * first, before it holds any of it (`due.ts::receiptPaysFirst`): said in
     * one line, last, where the seller owes anything — to which debt each part
     * goes and what is left to it, or without a figure where that cannot be
     * known exactly.
     *
     * **What the netting leaves owed to the community** is said to the seller
     * directly under it (`due.ts::communityLeftUnpaid`): a debt to the
     * community due by the last IOU the sale pays down that the sale is
     * predicted to leave unpaid.
     *
     * **A purchase made with no node answering** (`expected`) is told as it is
     * expected to be paid, not as it is paid: covered as far as the stretch of
     * the buyer's count reaches under the buyer's pass (`lib/pass.ts`), paid
     * to the seller when it reaches the ledger rather than when signed, and a
     * last line says what that rests on — the pass, the last day of its cover
     * window, and other purchases that may reach the ledger first — or that,
     * with no pass, the community covers none of it. The seller's lines say
     * themselves what they are: expected, if it reaches the ledger in time,
     * so that neither reads as a promise without the line after it.
     */
    import { _ } from 'svelte-i18n';

    import type { PaymentLine } from '../lib/trade';
    import { leftUnpaidPhrase, type FirstPayKind, type LeftUnpaid, type ReceiptFirst } from '../lib/due';
    import type { GuaranteeAgainstSales } from '../lib/sales';
    import { epochDate } from '../lib/epoch';
    import { formatNumber } from '../common/functions';

    export let line: PaymentLine;
    export let direction: 'buy' | 'sell';
    /** The seller and buyer, named: a display name, or "a new account (…)". */
    export let sellerName: string;
    export let buyerName: string;
    export let horizon: number | undefined = undefined;
    /** Off where a disclosure around it already names it ("How this is
     *  paid", on the buy form). */
    export let titled = true;
    /** The seller's: what its receipt pays first (`due.ts::receiptPaysFirst`),
     *  or null where it owes nothing the receipt reaches. */
    export let paysFirst: ReceiptFirst | null = null;
    /** The seller's, on a newcomer's first purchase it stands behind: what
     *  it sold in the last term, and whether it would stand behind more than
     *  that (`sales.ts::guaranteeAgainstSales`). Null says nothing: before
     *  the chain has run a term whole, or off the seller's side. */
    export let sales: GuaranteeAgainstSales | null = null;
    /** The member standing behind the buyer's first purchase, named, where
     *  the line is one (`line.stoodBy`). */
    export let stoodName = '';
    /** Whether the member standing behind this first purchase
     *  (`line.stoodBy`) is the reader: a seller it is not is paid the cover
     *  and answers for nothing of it. */
    export let stoodIsYou = false;
    /** The seller's: what the sale leaves owed to the community, due by the
     *  last IOU it pays down (`due.ts::communityLeftUnpaid`), or null. */
    export let unpaid: LeftUnpaid | null = null;
    /** A purchase made with no node answering: the last day its cover holds
     *  in (`pass.ts::coverUntilOf`), null where no pass stands behind it. */
    export let expected: { coverUntil: number | null } | null = null;

    /** One part of the receipt, in words: a debt it pays, by kind. */
    function firstPart(kind: FirstPayKind, value: number, after: boolean): string {
        const amount = formatNumber(value);
        switch (kind) {
            case 'lent':
                return $_('payment.firstLent', {
                    values: { amount },
                    default: `${amount} back to the members who lent your share of a default you stood behind`,
                });
            case 'leg':
                return $_('payment.firstLeg', {
                    values: { amount },
                    default: `${amount} to your share of a default you stood behind, owed to the community`,
                });
            case 'default':
                return $_('payment.firstDefault', { values: { amount }, default: `${amount} to your default` });
            default:
                return after
                    ? $_('payment.firstOtherDebts', { values: { amount }, default: `${amount} to your other debts` })
                    : $_('payment.firstDebts', { values: { amount }, default: `${amount} to your debts` });
        }
    }
    $: firstParts =
        paysFirst?.parts && paysFirst.parts.length > 0
            ? paysFirst.parts.map((p, i) => firstPart(p.kind, p.amount, i > 0)).join($_('payment.firstJoin', { default: ', ' }))
            : null;
    $: firstLeft = paysFirst?.left === null || paysFirst?.left === undefined ? null : formatNumber(paysFirst.left);
    $: firstLine = !paysFirst
        ? null
        : firstParts === null
          ? $_('payment.paysFirstUnknown', {
                default: 'What you are paid first pays what you owe, earliest due first; only what is left is yours.',
            })
          : (paysFirst.left ?? 0) > 0
            ? $_('payment.paysFirstLeft', {
                  values: { parts: firstParts, left: firstLeft },
                  default: `What you are paid first pays what you owe, earliest due first: ${firstParts}; ${firstLeft} is left to you, as negative debt.`,
              })
            : $_('payment.paysFirstAll', {
                  values: { parts: firstParts },
                  default: `What you are paid first pays what you owe, earliest due first: ${firstParts}; nothing is left to you.`,
              });

    $: amount = formatNumber(line.amount);
    $: nets = formatNumber(line.nets);
    $: rest = formatNumber(line.rest);
    $: fromBalance = line.fromBalance === null ? null : formatNumber(line.fromBalance);
    $: covered = line.covered === null ? null : formatNumber(line.covered);
    $: iou = line.iou === null ? null : formatNumber(line.iou);
    $: limit = line.stoodUpTo === null ? '' : formatNumber(line.stoodUpTo);
    $: soldFigure = sales ? formatNumber(sales.sold) : '';
    $: behindFigure = sales ? formatNumber(sales.behind) : '';
</script>

<div class="payment-line">
    {#if titled}
        <span class="title">
            {#if expected}
                {$_('payment.titleExpected', { values: { amount }, default: `How ${amount} is expected to be paid` })}
            {:else}
                {$_('payment.title', { values: { amount }, default: `How ${amount} is paid` })}
            {/if}
        </span>
    {/if}
    <ul>
        {#if line.nets > 0}
            <li>
                {#if direction === 'buy'}
                    {$_('payment.netsBuy', {
                        values: { amount: nets, seller: sellerName },
                        default: `${nets} pays down what ${sellerName} owes you, earliest due first.`,
                    })}
                {:else}
                    {$_('payment.netsSell', {
                        values: { amount: nets, buyer: buyerName },
                        default: `${nets} pays down what you owe ${buyerName}, earliest due first.`,
                    })}
                {/if}
            </li>
            {#if direction === 'sell' && unpaid}
                <li class="unpaid">{leftUnpaidPhrase(unpaid, $_, $epochDate)}</li>
            {/if}
        {/if}
        {#if line.rest > 0}
            {#if fromBalance === null}
                <!-- "The rest" only where a netting line stands above it to be the rest of. -->
                <li>
                    {#if line.nets > 0}
                        {$_('payment.balanceUnknown', {
                            values: { amount: rest, buyer: buyerName },
                            default: `The rest, ${rest}, comes first from ${buyerName}'s negative debt, as far as it reaches; this screen does not show their negative debt.`,
                        })}
                    {:else}
                        {$_('payment.balanceUnknownWhole', {
                            values: { amount: rest, buyer: buyerName },
                            default: `${rest} comes first from ${buyerName}'s negative debt, as far as it reaches; this screen does not show their negative debt.`,
                        })}
                    {/if}
                </li>
            {:else if (line.fromBalance ?? 0) > 0}
                <li>
                    {#if direction === 'buy'}
                        {$_('payment.balanceBuy', {
                            values: { amount: fromBalance },
                            default: `${fromBalance} from your negative debt, its newest part first.`,
                        })}
                    {:else}
                        {$_('payment.balanceSell', {
                            values: { amount: fromBalance, buyer: buyerName },
                            default: `${fromBalance} from ${buyerName}'s negative debt.`,
                        })}
                    {/if}
                </li>
            {/if}
            {#if line.term === 'none'}
                <li>
                    {$_('payment.noTerm', {
                        default: "It has no due date, so it books nothing: the ledger refuses it unless what the seller owes the buyer and the buyer's negative debt pay it in full.",
                    })}
                </li>
            {:else}
                {#if line.term === 'beyond-horizon'}
                    <li>
                        {$_('payment.beyondHorizon', {
                            values: { horizon },
                            default: `It falls due past the ${horizon} days the community covers, so the community covers none of it.`,
                        })}
                    </li>
                {/if}
                {#if covered === null}
                    <li>
                        {#if direction === 'buy' && line.stoodBy !== null}
                            {$_('payment.coverStoodBuy', {
                                values: { member: stoodName, limit, seller: sellerName },
                                default: `What your negative debt leaves is covered by the community as far as ${stoodName}'s standing reaches, up to ${limit}, since ${stoodName} stands behind your first purchase, and owed to ${sellerName} as an IOU beyond it. If you do not pay, ${stoodName} owes the community what it covered and you then owe it to them.`,
                            })}
                        {:else if line.stoodBy !== null}
                            {$_('payment.coverStoodSellUnknown', {
                                values: { member: stoodName, limit, buyer: buyerName },
                                default: `What their negative debt leaves is covered by the community as far as ${stoodName}'s standing reaches, up to ${limit}, since ${stoodName} stands behind ${buyerName}'s first purchase, and left to you as an IOU beyond it; how far it reaches is not known yet.`,
                            })}
                        {:else if direction === 'buy' && line.guaranteed}
                            {$_('payment.coverGuaranteeBuy', {
                                values: { amount: rest, seller: sellerName },
                                default: `${rest} is covered by the community as far as ${sellerName}'s standing reaches, and owed to ${sellerName} as an IOU beyond it. If you do not pay, they owe the community what it covered and you then owe it to them.`,
                            })}
                        {:else if line.guaranteed}
                            {$_('payment.coverGuaranteeSellUnknown', {
                                values: { amount: rest, buyer: buyerName },
                                default: `${rest} is covered by the community as far as your standing reaches, and left to you as an IOU beyond it; how far it reaches is not known yet. If ${buyerName} never pays, you owe the community what it covered and they then owe it to you.`,
                            })}
                        {:else if direction === 'buy'}
                            {$_('payment.coverUnknownBuy', {
                                values: { seller: sellerName },
                                default: `What your negative debt leaves is covered by the community as far as your capacity reaches, and owed to ${sellerName} as an IOU beyond it; your capacity is not known yet.`,
                            })}
                        {:else}
                            {$_('payment.coverUnknownSell', {
                                values: { buyer: buyerName },
                                default: `What their negative debt leaves is covered by the community as far as ${buyerName}'s capacity reaches, and left to you as an IOU beyond it; their capacity is not known yet.`,
                            })}
                        {/if}
                    </li>
                {:else}
                    {#if (line.covered ?? 0) > 0}
                        <li>
                            {#if direction === 'buy'}
                                {$_('payment.coveredBuy', {
                                    values: { amount: covered },
                                    default: `${covered} covered by the community: a debt of yours to the community, which whatever you are paid next pays down.`,
                                })}
                            {:else if line.stoodBy !== null && !stoodIsYou}
                                {$_('payment.coveredSellStood', {
                                    values: { amount: covered, buyer: buyerName, member: stoodName },
                                    default: `${covered} covered by the community on ${stoodName}'s standing and paid to you now: ${buyerName} owes it to the community, not to you, and if they do not pay it, ${stoodName} owes it, not you.`,
                                })}
                            {:else if line.guaranteed}
                                {$_('payment.coveredSellGuarantee', {
                                    values: { amount: covered, buyer: buyerName },
                                    default: `${covered} covered by the community on your standing and paid to you now: ${buyerName} owes it to the community, not to you. You stand behind it with two terms of your sales: if they do not pay by its date, you owe the community what it covered two terms later, and they then owe it to you; paying it earns them standing.`,
                                })}
                            {:else if expected}
                                {$_('payment.coveredSellExpected', {
                                    values: { amount: covered, buyer: buyerName },
                                    default: `If it reaches the ledger in time, up to ${covered} is expected to be covered by the community and paid to you: ${buyerName} then owes it to the community, not to you.`,
                                })}
                            {:else if line.bounds}
                                {$_('payment.coveredSellUpTo', {
                                    values: { amount: covered, buyer: buyerName },
                                    default: `Up to ${covered} covered by the community and paid to you now: ${buyerName} owes it to the community, not to you.`,
                                })}
                            {:else}
                                {$_('payment.coveredSell', {
                                    values: { amount: covered, buyer: buyerName },
                                    default: `${covered} covered by the community and paid to you now: ${buyerName} owes it to the community, not to you.`,
                                })}
                            {/if}
                        </li>
                        {#if direction === 'sell' && line.guaranteed && sales}
                            <li class="sales" class:over={sales.over}>
                                {#if sales.sold > 0}
                                    {$_('payment.soldLastTerm', {
                                        values: { amount: soldFigure },
                                        default: `You sold ${soldFigure} in the last term.`,
                                    })}
                                {:else}
                                    {$_('payment.soldNothingLastTerm', { default: 'You sold nothing in the last term.' })}
                                {/if}
                                {#if sales.over}
                                    {$_('payment.behindOverSales', {
                                        values: { amount: behindFigure },
                                        default: `With this you would stand behind ${behindFigure}, more than two terms of those sales.`,
                                    })}
                                {/if}
                            </li>
                        {/if}
                    {/if}
                    {#if (line.iou ?? 0) > 0}
                        <li class="iou">
                            {#if direction === 'buy'}
                                {$_('payment.iouBuy', {
                                    values: { amount: iou, seller: sellerName },
                                    default: `${iou} as an IOU ${sellerName} holds on you: nobody covers it, and whatever you are paid later pays it down, your earliest-due debts first.`,
                                })}
                            {:else if line.bounds}
                                {$_('payment.iouSellAtMost', {
                                    values: { amount: iou, buyer: buyerName },
                                    default: `At most ${iou} is left as an IOU you hold on ${buyerName}: paid from what they are paid later, and yours alone if they never are.`,
                                })}
                            {:else}
                                {$_('payment.iouSell', {
                                    values: { amount: iou, buyer: buyerName },
                                    default: `${iou} is left as an IOU you hold on ${buyerName}: paid from what they are paid later, and yours alone if they never are.`,
                                })}
                            {/if}
                        </li>
                    {:else if direction === 'sell'}
                        <li>
                            {#if expected}
                                {$_('payment.paidInFullExpected', {
                                    default: 'If it reaches the ledger in time, nothing is expected to be left to you as an IOU.',
                                })}
                            {:else}
                                {$_('payment.paidInFull', {
                                    default: 'Nothing is left to you as an IOU: you are paid in full when it is signed.',
                                })}
                            {/if}
                        </li>
                    {/if}
                {/if}
            {/if}
        {/if}
        {#if direction === 'sell' && firstLine}
            <li class="pays-first">{firstLine}</li>
        {/if}
        {#if expected}
            <li class="expected">
                {#if expected.coverUntil === null}
                    {direction === 'buy'
                        ? $_('payment.expectedNoPassBuy', { default: 'Expected, not yet booked: with no pass, the community covers none of it.' })
                        : $_('payment.expectedNoPassSell', {
                              default: 'Expected, not yet booked: with no pass this device can count on, expect the community to cover none of it.',
                          })}
                {:else if direction === 'buy'}
                    {$_('payment.expectedBuy', {
                        values: { date: $epochDate(expected.coverUntil) },
                        default: `Expected, not yet booked. It holds if it reaches the ledger by ${$epochDate(expected.coverUntil)}, the end of your pass's cover window; after that, what the community would cover is an IOU too. Purchases that reach the ledger first, yours or other members', may draw on the same cover.`,
                    })}
                {:else}
                    {$_('payment.expectedSell', {
                        values: { buyer: buyerName, date: $epochDate(expected.coverUntil) },
                        default: `Expected, not yet booked. It rests on ${buyerName}'s pass, which validators holding more than a third of the voting power signed, and on what you signed under it already. It holds if it reaches the ledger by ${$epochDate(expected.coverUntil)}; after that, what the community would cover is an IOU too. Purchases that reach the ledger first may draw on the same cover.`,
                    })}
                {/if}
            </li>
        {/if}
    </ul>
</div>

<style>
    .payment-line {
        display: flex;
        flex-direction: column;
        gap: 4px;
        font-size: 0.85rem;
        line-height: 1.45;
    }
    .title {
        font-weight: 600;
    }
    li.expected {
        font-style: italic;
    }
    ul {
        margin: 0;
        padding-left: 1.2em;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    li.iou,
    li.unpaid,
    li.sales.over {
        color: #e65100;
    }
    :global(.dark-theme) li.iou,
    :global(.dark-theme) li.unpaid,
    :global(.dark-theme) li.sales.over {
        color: #ffcc80;
    }
</style>
