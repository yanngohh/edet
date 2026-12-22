<script lang="ts">
    /**
     * **What a purchase request binds its signers to**, beneath its summary
     * line: the day anything it books falls due, how it is paid part by part,
     * and the arbitration panel it pins, if any.
     *
     * A seller signed a purchase carrying a panel without ever being shown the
     * panel — who sits on it, how many must attest, when its window closes and
     * what it may award — although an award is paid BY the seller. And the
     * summary above never said when the debt falls due, which is the one date
     * the signature commits somebody to. Both are read off the transaction
     * itself (`lib/trade.ts::tradeTermsOf`), never off anything the node says
     * about it; how it is paid is read off the parties' figures as this reader
     * holds them (`lib/trade.ts::paymentLine`) — or, where the page holds a
     * dry run of this envelope that served it (`booked`), off what the
     * ledger said it books. A sale that only nets has no terms, and its seller
     * reads only what it leaves owed to the community
     * (`lib/due.ts::communityLeftUnpaid`).
     */
    import { _ } from 'svelte-i18n';

    import ConfirmMark from './ConfirmMark.svelte';
    import Explain from './Explain.svelte';
    import MemberChip from './MemberChip.svelte';
    import PaymentLine from './PaymentLine.svelte';
    import { confirmMember, type Confirmation } from '../lib/confirm';
    import { partyMember, type BookedView, type ContractView, type MemberDetail, type Party } from '../lib/api';
    import { contractsList, membersList, myMember, networkView, paramsView } from '../lib/node';
    import { memberName, othersRounded } from '../lib/display';
    import { epochDate } from '../lib/epoch';
    import { decidingFew } from '../lib/arbitration';
    import { communityLeftUnpaid, leftUnpaidPhrase, lineLeftUnpaid, receiptPaysFirst, type LeftUnpaid } from '../lib/due';
    import { listsBeneficiaries } from '../lib/lapse';
    import { MINOR, nettable, netsEntirely, owedTo, toMinor, totalOwed } from '../lib/repay';
    import { directionOf, guaranteeReach, paymentLine, stoodBehind, tradeTermsOf } from '../lib/trade';
    import { guaranteeAgainstSales } from '../lib/sales';
    import { formatNumber } from '../common/functions';

    export let tx: Record<string, any>;
    /** The viewer as a party: a member id, or the key a newcomer holds. */
    export let viewer: Party | null = null;
    /** Off where the summary line above already names the due date. */
    export let showDue = true;
    /** What a dry run of this envelope said the ledger books, where the page
     *  holds one that served it (`CheckResult.booked`): the cover and the
     *  IOU, exact, in place of the bounds. */
    export let booked: BookedView | null = null;
    /** Off where the page says how it is paid itself. The terms and the
     *  panel are the transaction's own and stay. */
    export let payment = true;
    /**
     * **A code signed with no node answering**, read by its seller: paid when
     * the ledger orders it, on the figures of that moment, within the stretch
     * of the buyer's count it claims and the cover window of the buyer's pass
     * (`lib/submit.ts::offlineReading`). The line is then how it is expected
     * to be paid: covered up to `room` (minor units, nothing without a pass
     * this device stands on), the buyer's negative debt unknown, and the last
     * day the cover holds in (`coverUntil`, null with no pass).
     */
    export let expected: { room: number; coverUntil: number | null } | null = null;

    // Read against this member's own contracts: a sale that only nets what its
    // seller owes its buyer has no terms to show (`lib/trade.ts`).
    $: dust = $networkView?.dust ?? 0;
    $: terms = tradeTermsOf(tx, $contractsList, dust);
    $: epoch = $networkView?.epoch;
    $: horizon = $networkView?.cover_horizon_epochs;
    $: direction = terms ? directionOf(terms, viewer) : null;
    /**
     * **The BUYER's figures**, which are what decide how a purchase is paid:
     * exact for the viewer's own (their detail view, or zero for a key nobody
     * has backed and that holds nothing), and for somebody else's the served
     * capacity and balance, rounded UP where amounts are sealed.
     * `paymentLine` turns that into bounds.
     */
    $: buyerId = terms && 'Member' in terms.buyer ? terms.buyer.Member : null;
    $: sellerId = terms && 'Member' in terms.seller ? terms.seller.Member : null;
    $: own = direction === 'buy' && $myMember !== null && buyerId !== null && $myMember.id === buyerId;
    $: buyerBalance = !terms
        ? null
        : expected && !own
          ? null
          : buyerId === null
            ? 0
            : own
              ? ($myMember?.balance ?? null)
              : ($membersList.find((m) => m.id === buyerId)?.balance ?? null);
    /**
     * **A first purchase on an invitation**: the buyer is a key with no row,
     * seated by the seller's signature, and the ledger covers it on the
     * SELLER's standing (`sale::guarantee`), bounded by what the seller may
     * confer. The seller reads that off their own `conferrable`; the buyer
     * cannot read it, and the line says whose standing it is instead.
     */
    $: guarantor = !!terms && buyerId === null && sellerId !== null;
    /**
     * **A corridor row is read exact**, whatever `SealAmounts` says: a
     * community's position toward another community is public
     * (`disclose::full_access`), so the line is its balance and cover and not a
     * bound. There is no invitation here either: the row seats a newcomer and
     * no member's standing stands behind the first payment.
     */
    $: corridorBuyer = buyerId !== null && typeof $membersList.find((m) => m.id === buyerId)?.corridor === 'string';
    $: buyerCapacity = ((): number | undefined => {
        if (!terms) return undefined;
        if (buyerId === null) return guarantor && direction === 'sell' ? guaranteeReach($myMember?.conferrable, $paramsView) : undefined;
        if (own) return $myMember?.capacity;
        return $membersList.find((m) => m.id === buyerId)?.capacity;
    })();
    /**
     * **A first purchase another member stands behind** (`lib/trade.ts::
     * stoodBehind`): a buyer seated by selling to a member, whose first
     * purchase that member covers on its standing while the window stands.
     * Read off the buyer's own detail, or its row; what the member may confer
     * only the member reads, so to anybody else the line says whose standing
     * it is rather than promising an IOU.
     */
    $: buyerStood = buyerId === null ? null : own ? $myMember?.stood : $membersList.find((m) => m.id === buyerId)?.stood;
    $: stood = stoodBehind(
        buyerStood,
        epoch,
        (id) => $membersList.find((m) => m.id === id)?.status,
        $myMember ? { id: $myMember.id, conferrable: guaranteeReach($myMember.conferrable, $paramsView) } : null,
    );
    $: stoodName = stood ? $memberName(stood.by) : '';
    /** What the seller owes the buyer by IOU, which nets first: both parties
     *  hold these rows, so the figure is exact from either side. */
    $: owedByIou = sellerId !== null && buyerId !== null ? totalOwed(owedTo($contractsList, sellerId, buyerId)) : 0;
    $: line =
        terms && direction
            ? paymentLine({
                  amount: terms.amount,
                  owedByIou,
                  balance: buyerBalance,
                  capacity: expected ? expected.room / MINOR : buyerCapacity,
                  rounded: !expected && !own && buyerId !== null && $othersRounded && !corridorBuyer,
                  maturityEpochs: terms.maturityEpochs,
                  coverHorizon: horizon,
                  dust,
                  guarantor: expected ? false : guarantor,
                  booked: expected ? null : booked,
                  stood: expected ? null : stood,
              })
            : null;
    /**
     * **What the seller's receipt pays first**, where the viewer is the
     * seller (`due.ts::receiptPaysFirst`), off its own rows: what it is paid
     * now is what nets aside, the balance and the cover, the price less the
     * IOU — exact where the line is (a dry run's `booked`, or the figures
     * themselves), or where no IOU is left at all; otherwise a bound, and the
     * line names no figure.
     */
    $: sellerSelf = direction === 'sell' && sellerId !== null && $myMember !== null && $myMember.id === sellerId;
    $: received =
        line && line.covered !== null && line.iou !== null && (!line.bounds || line.iou === 0)
            ? (toMinor(line.rest) - toMinor(line.iou)) / MINOR
            : null;
    $: paysFirst =
        sellerSelf && line && line.rest > 0 && $myMember
            ? receiptPaysFirst({
                  owes: $myMember.owes,
                  me: $myMember.id,
                  debt: $myMember.debt,
                  received,
                  netted: buyerId !== null && line.nets > 0 ? { creditor: buyerId, amount: line.nets } : null,
                  listing: listsBeneficiaries($myMember),
              })
            : null;
    /**
     * **What the sale leaves owed to the community**, where the viewer is the
     * seller and the sale nets (`due.ts::lineLeftUnpaid`), off its own rows
     * and the receipt as `paysFirst` reads it.
     */
    $: unpaid = sellerSelf && line && buyerId !== null && $myMember ? lineLeftUnpaid(line, $myMember, buyerId) : null;
    /**
     * **A sale that only nets, read by its seller** (`repay.ts::netsEntirely`):
     * it pays the seller nothing, so what the netting leaves owed to the
     * community is what the sale leaves; a remainder at or below dust that the
     * buyer's negative debt may pay leaves it a bound.
     */
    function onlyNetsUnpaid(sale: Record<string, any>, me: MemberDetail, book: ContractView[]): LeftUnpaid | null {
        const seller = partyMember(sale.seller);
        const buyer = partyMember(sale.buyer);
        if (seller !== me.id || buyer === null) return null;
        const netted = nettable(owedTo(book, seller, buyer), sale.amount);
        return communityLeftUnpaid({
            owes: me.owes,
            me: me.id,
            debt: me.debt,
            received: toMinor(sale.amount) === toMinor(netted) ? 0 : null,
            netted: { creditor: buyer, amount: netted },
            listing: listsBeneficiaries(me),
        });
    }
    $: onlyNets =
        !terms && $myMember && viewer && partyMember(viewer) === $myMember.id && netsEntirely(tx, $contractsList, dust)
            ? onlyNetsUnpaid(tx.Sale, $myMember, $contractsList)
            : null;
    /**
     * **A newcomer's first purchase, against the seller's own sales**
     * (`sales.ts::guaranteeAgainstSales`): what the seller sold in the last
     * term, read off its own detail, and what it would stand behind with this
     * cover added to its open guarantees: its invitation, or the first
     * purchase of a newcomer it bought from. Nothing before the chain has run
     * a term whole.
     */
    $: standsItself = guarantor || (!!line && line.stoodBy !== null && line.stoodBy === $myMember?.id);
    $: sales =
        sellerSelf && standsItself && line?.guaranteed && $myMember
            ? guaranteeAgainstSales($myMember, $myMember.id, line.covered, $contractsList)
            : null;
    /** One expression for the short key, used as the value AND inside the
     *  default, or the drift gate reads the ellipsis as fixed text. */
    function newAccount(k: number[]): string {
        const short = `${k.map((x) => x.toString(16).padStart(2, '0')).join('').slice(0, 8)}…`;
        return $_('txkind.newAccount', { values: { key: short }, default: `a new account (${short})` });
    }
    $: nameOf = (p: Party): string => ('Member' in p ? $memberName(p.Member) : newAccount(p.Key));
    $: dueDate = terms && typeof epoch === 'number' ? $epochDate(epoch + terms.maturityEpochs) : null;
    // **Whether the validators signed the figures the line is read from**
    // (`lib/confirm.ts`): the viewer's own standing where they are the buyer,
    // the buyer's row where they are the seller. A key has no row to confirm.
    let figures: Confirmation | null = null;
    $: buyerRow = buyerId === null || own ? undefined : $membersList.find((m) => m.id === buyerId);
    $: if (own && buyerId !== null && $myMember) {
        void confirmMember('standing', buyerId, $myMember).then((c) => (figures = c));
    } else if (buyerRow && buyerId !== null) {
        void confirmMember('row', buyerId, buyerRow).then((c) => (figures = c));
    }
    $: closeDate = terms?.arb && typeof epoch === 'number' ? $epochDate(epoch + terms.arb.window_epochs) : null;
</script>

{#if terms}
    <div class="trade-terms">
        {#if showDue && terms.maturityEpochs > 0}
        <span class="line">
            {#if dueDate !== null}
                {$_('terms.due', {
                    values: { date: dueDate, epochs: terms.maturityEpochs },
                    default: `Whatever it books falls due ${dueDate} — ${terms.maturityEpochs} days after it is signed.`,
                })}
            {:else}
                {$_('terms.dueIn', {
                    values: { epochs: terms.maturityEpochs },
                    default: `Whatever it books falls due ${terms.maturityEpochs} days after it is signed.`,
                })}
            {/if}
        </span>
        {/if}

        {#if payment && line && direction}
            {#if buyerId !== null}<ConfirmMark status={figures} account />{/if}
            <PaymentLine
                {line}
                {direction}
                sellerName={nameOf(terms.seller)}
                buyerName={nameOf(terms.buyer)}
                {horizon}
                {paysFirst}
                {sales}
                {stoodName}
                stoodIsYou={!!line && line.stoodBy !== null && line.stoodBy === $myMember?.id}
                {unpaid}
                expected={expected ? { coverUntil: expected.coverUntil } : null}
            />
        {/if}

        {#if terms.arb}
            <div class="panel">
                <span class="panel-title">{$_('terms.panelTitle', { default: 'Arbitration panel' })}</span>
                <div class="arbiters">
                    {#each terms.arb.arbiters as a (a)}
                        <MemberChip memberId={a} size={20} />
                    {/each}
                </div>
                <span class="line">
                    {#if closeDate !== null}
                        {$_('terms.panelLine', {
                            values: {
                                quorum: terms.arb.quorum,
                                count: terms.arb.arbiters.length,
                                date: closeDate,
                                cap: formatNumber(terms.arb.award_cap),
                            },
                            default: `At least ${terms.arb.quorum} of ${terms.arb.arbiters.length} must attest · window closes ${closeDate} · award ceiling ${formatNumber(terms.arb.award_cap)}`,
                        })}
                    {:else}
                        {$_('terms.panelLineIn', {
                            values: {
                                quorum: terms.arb.quorum,
                                count: terms.arb.arbiters.length,
                                epochs: terms.arb.window_epochs,
                                cap: formatNumber(terms.arb.award_cap),
                            },
                            default: `At least ${terms.arb.quorum} of ${terms.arb.arbiters.length} must attest · window closes ${terms.arb.window_epochs} days after signing · award ceiling ${formatNumber(terms.arb.award_cap)}`,
                        })}
                    {/if}
                </span>
                <span class="line">
                    {$_('terms.panelDecidingFew', {
                        values: { few: decidingFew(terms.arb.quorum), count: terms.arb.arbiters.length },
                        default: `If the others do not attest, ${decidingFew(terms.arb.quorum)} of ${terms.arb.arbiters.length} arbiters who agree decide the award.`,
                    })}
                </span>
                <Explain
                    summary={$_('terms.panelSummary', {
                        default: "It is the buyer's remedy if what was sold is not delivered, and it cannot be changed once signed.",
                    })}
                >
                    {$_('terms.panelBody', {
                        default:
                            "When the window closes, and only if at least the quorum attested, the median of every attestation is what the seller pays the buyer back — up to the ceiling, and never more than the amount: from the seller's negative debt first, and as an IOU the buyer holds for the rest.",
                    })}
                </Explain>
            </div>
        {/if}
    </div>
{:else if payment && onlyNets}
    <div class="trade-terms">
        <span class="line unpaid">{leftUnpaidPhrase(onlyNets, $_, $epochDate)}</span>
    </div>
{/if}

<style>
    .trade-terms {
        display: flex;
        flex-direction: column;
        gap: 6px;
        font-size: 0.85rem;
    }
    .line {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        line-height: 1.45;
    }
    .line.unpaid {
        color: #e65100;
    }
    :global(.dark-theme) .line.unpaid {
        color: #ffcc80;
    }
    .panel {
        border: 1px dashed var(--mdc-theme-text-hint-on-background, #ccc);
        border-radius: 8px;
        padding: 8px 12px;
        display: flex;
        flex-direction: column;
        gap: 6px;
    }
    :global(.dark-theme) .panel {
        border-color: rgba(255, 255, 255, 0.15);
    }
    .panel-title {
        font-weight: 600;
    }
    .arbiters {
        display: flex;
        flex-wrap: wrap;
        gap: 6px 12px;
    }
</style>
