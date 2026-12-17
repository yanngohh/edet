<script lang="ts">
    /**
     * A buyer's code under review: the purchase it carries, who it comes
     * from, what signing it does, and whether the ledger would take it now.
     * The buyer's signature was checked before this card existed; the
     * seller's is what the one button adds.
     */
    import { _ } from 'svelte-i18n';
    import Explain from './Explain.svelte';
    import { onMount } from 'svelte';
    import Button, { Label } from '@smui/button';
    import SigningRow from './SigningRow.svelte';

    import DefaultNote from './DefaultNote.svelte';
    import MemberChip from './MemberChip.svelte';
    import TradeTerms from './TradeTerms.svelte';
    import { contractsList, membersList, myMember, networkView } from '../lib/node';
    import { currentActorId } from '../lib/actors';
    import { asMember, type BookedView } from '../lib/api';
    import { memberName, othersRounded } from '../lib/display';
    import { inDefaultOf } from '../lib/inDefault';
    import { epochDate } from '../lib/epoch';
    import { txSummary } from '../lib/txSummary';
    import { formatNumber } from '../common/functions';
    import { acceptOffer, checkOffer, rejectionMessage } from '../lib/submit';
    import { dropScannedOffer, type VerifiedOffer } from '../lib/offer';
    import { canSeat, seatBlocker, seatsNow } from '../lib/seats';

    export let verified: VerifiedOffer;

    const asRecord = (tx: unknown) => tx as Record<string, any>;

    let busy = false;
    let check: { ok: boolean; code?: string; booked?: BookedView } | null = null;

    $: summary = txSummary(verified.tx as Record<string, any>, {
        t: $_,
        nameOf: $memberName,
        fmt: (n, d) => formatNumber(n, d ?? 2),
        dateOf: $epochDate,
        epoch: $networkView?.epoch,
        coverHorizon: $networkView?.cover_horizon_epochs,
        me: $currentActorId,
    });
    $: buyerHex = verified.offer.buyerKeyHex;
    $: short = `${buyerHex.slice(0, 8)}…`;
    // A code composed before the buyer's account existed may arrive after it
    // does — their first trade landed from somebody else meanwhile. Then this
    // is an ordinary purchase, and the card says so instead of promising a
    // seat.
    $: buyerRow = $membersList.find((m) => m.keys?.includes(buyerHex));
    $: buyerId = buyerRow?.id ?? null;
    /** **A member buying while in default** is said so, in its own line
     *  (`lib/inDefault.ts`). */
    $: buyerDefault =
        buyerId === null
            ? null
            : inDefaultOf(buyerId, buyerRow, $othersRounded && typeof buyerRow?.corridor !== 'string', $networkView?.dust ?? 0, [
                  ...$contractsList,
                  ...($myMember?.owed ?? []),
              ]);
    $: bondPos = $myMember?.operation_bond;
    // What this member can bring in now (`seatsNow`), the home's count.
    $: seatsLeft = seatsNow(bondPos);
    // A newcomer's purchase seats them out of THIS member's reach. Refused
    // here, in the wallet's words, rather than at the signature the buyer
    // cannot see.
    $: noSeat = buyerId === null && !canSeat(bondPos);
    // Which budget stops it: no seat at all, or seats with nothing free for
    // the bond beside one. "Your standing carries no seat" under a count of
    // ten read as a contradiction on the handset (walk 3, 2026-10-06).
    $: blocker = noSeat ? seatBlocker(bondPos) : null;

    onMount(() => {
        void checkOffer(verified).then((r) => (check = r));
    });

    async function sign() {
        busy = true;
        try {
            await acceptOffer(verified);
        } finally {
            busy = false;
        }
    }
</script>

<div class="offer-card">
    <div class="head">
        <span class="summary">{summary}</span>
    </div>
    <div class="meta">
        <span class="from">
            {$_('requests.from', { default: 'from' })}
            {#if buyerId !== null}
                <MemberChip memberId={buyerId} size={20} />
            {:else}
                {$_('requests.newcomer', { values: { key: short }, default: `a new account (${short})` })}
            {/if}
        </span>
        <span class="digest mono">{verified.digestHex.slice(0, 12)}…</span>
    </div>
    {#if buyerId !== null && buyerDefault}<DefaultNote member={buyerId} known={buyerDefault} />{/if}
    <TradeTerms
        showDue={false}
        tx={asRecord(verified.tx)}
        viewer={$currentActorId === null ? null : asMember($currentActorId)}
        booked={check?.booked ?? null}
    />
    <!-- Two instances rather than one with a conditional body: a member's
         case has nothing to fold, and an expander over an empty detail is a
         control that does nothing. -->
    {#if buyerId !== null}
        <Explain
            tone="notice"
            icon="info"
            summary={$_('offers.member', { default: 'They are a member already, so this is paid like any other purchase.' })}
        />
    {:else}
        <Explain
            term="newcomer"
            tone="notice"
            icon="info"
            summary={$_('offers.newAccountSummary', {
                default: 'This trade creates their account. Your standing covers it as far as it reaches; the rest is an IOU you hold alone.',
            })}
        >
            {$_('offers.newAccount', {
                default:
                    'It holds one of the newcomers you can bring in for as long as that account exists. Your standing stands behind this first purchase: if they do not pay, you owe the community what it covered and they owe it to you. Nothing else binds them but the arbitration they named, if any.',
            })}
            {#if seatsLeft !== null}
                {$_('offers.seatsLeft', {
                    values: { count: seatsLeft },
                    default: `Newcomers you can bring in: ${seatsLeft}.`,
                })}
            {/if}
        </Explain>
        {#if noSeat && blocker === 'headroom'}
            <p class="invalid" role="alert">
                {$_('offers.noSeatHeadroom', {
                    default: 'This purchase cannot open their account today: opening one also sets a small part of your standing aside, and none of it is free yet. Selling pays down what you owe and frees it; until then, take cash for it.',
                })}
            </p>
        {:else if noSeat}
            <p class="invalid" role="alert">
                {$_('offers.noSeat', {
                    default: 'Your standing can bring in no newcomer right now, so this purchase cannot open their account. Take cash for it today, or try again once your standing has grown, or once a customer who owes you has standing.',
                })}
            </p>
        {/if}
    {/if}
    <!-- The ledger's own answer, unless the card has already said why it
         cannot be signed: the two said one thing twice. -->
    {#if check && !check.ok && !noSeat}
        <p class="invalid" role="alert">
            {$_('requests.invalidNow', {
                values: { reason: rejectionMessage(check.code ?? 'ET-UNKNOWN') },
                default: `As things stand this would be rejected: ${rejectionMessage(check.code ?? 'ET-UNKNOWN')}`,
            })}
        </p>
    {/if}
    <SigningRow working={busy} min="9rem">
        <Button variant="raised" disabled={busy || noSeat} onclick={sign}>
            <Label>{$_('offers.sign', { default: 'Sign it' })}</Label>
        </Button>
        <Button variant="outlined" disabled={busy} onclick={() => dropScannedOffer(verified.digestHex)}>
            <Label>{$_('offers.discard', { default: 'Discard' })}</Label>
        </Button>
    </SigningRow>
</div>

<style>
    .offer-card {
        border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
        border-left: 4px solid #1565c0;
        border-radius: 8px;
        padding: 12px 16px;
        background: var(--mdc-theme-surface, #fff);
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    :global(.dark-theme) .offer-card {
        background: #1e1e1e;
        border-top-color: rgba(255, 255, 255, 0.1);
        border-right-color: rgba(255, 255, 255, 0.1);
        border-bottom-color: rgba(255, 255, 255, 0.1);
        border-left-color: #64b5f6;
    }
    .summary {
        font-weight: 600;
    }
    .meta {
        display: flex;
        align-items: center;
        gap: 12px;
        flex-wrap: wrap;
        font-size: 0.85rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .from {
        display: inline-flex;
        align-items: center;
        gap: 6px;
    }
    .mono {
        font-family: monospace;
        margin-left: auto;
    }
    .invalid {
        margin: 0;
        font-size: 0.85rem;
        color: var(--mdc-theme-error, #d32f2f);
    }
</style>
