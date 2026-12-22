<script lang="ts">
    /**
     * A buyer's code under review: the purchase it carries, who it comes
     * from, what signing it does, and whether the ledger would take it now.
     * The buyer's signature was checked before this card existed; the
     * seller's is what the one button adds.
     *
     * **While no node answers** (`lib/offline.ts`) the same card signs the
     * same code and keeps the envelope on this device instead of sending it
     * (`lib/submit.ts::holdOffer`), then hands it back to the intake to show
     * as the signed code. There is no dry run to ask, so the card reads the
     * code itself (`offlineReading`): the buyer's pass, which it stands on
     * where validators holding more than a third of the voting power signed
     * the same bytes, for this network, at the epoch the purchase names, for
     * the key that signed it and not past its end — and says why not where
     * it does not; how the purchase is expected to be paid, covered as far as
     * the stretch the buyer signed reaches from the pass's top and past what
     * this device signed under that pass already, to its ceiling, the rest
     * an IOU; and, before the member taps, why this device will not sign it
     * offline: a buyer it cannot place, a closed window, a refusal it can see
     * on what it last read, or the ceiling on one buyer the member wrote
     * themselves. A code it signed already (the same digest, whatever pass
     * comes beside it) it says is signed and waiting, and does not sign
     * again.
     *
     * **A buyer's code names the buyer by key**, and a key the ledger has
     * seated buys as its account (`state::sale`). So a key that is a member's
     * — in the members list, or offline in the accounts the validators named
     * to this device — is shown as that member, headline and terms alike, and
     * the newcomer's words are kept for a key nobody holds. Offline the
     * account the buyer's pass names is the one shown, a stranger to this
     * device included.
     */
    import { _ } from 'svelte-i18n';
    import Explain from './Explain.svelte';
    import { createEventDispatcher, onMount } from 'svelte';
    import Button, { Label } from '@smui/button';
    import SigningRow from './SigningRow.svelte';

    import DefaultNote from './DefaultNote.svelte';
    import MemberChip from './MemberChip.svelte';
    import TradeTerms from './TradeTerms.svelte';
    import { contractsList, membersList, myMember, networkView } from '../lib/node';
    import { currentActorId } from '../lib/actors';
    import { asMember, type BookedView } from '../lib/api';
    import { addressOf, memberName, othersRounded, shortAddress } from '../lib/display';
    import { nicknames } from '../lib/names';
    import { inDefaultOf } from '../lib/inDefault';
    import { epochDate } from '../lib/epoch';
    import { txSummary } from '../lib/txSummary';
    import { formatNumber } from '../common/functions';
    import { acceptOffer, checkOffer, holdOffer, holdRefusalMessage, offlineReading, rejectionMessage } from '../lib/submit';
    import type { PassDoubt } from '../lib/pass';
    import { dropScannedOffer, type VerifiedOffer } from '../lib/offer';
    import { offline } from '../lib/offline';
    import { namedByKey } from '../lib/named';
    import { waitingPurchases, type WaitingPurchase } from '../lib/cosigned';
    import { acceptancePolicy } from '../lib/policy';
    import { canSeat, seatBlocker, seatsNow } from '../lib/seats';

    export let verified: VerifiedOffer;

    const dispatch = createEventDispatcher<{ held: WaitingPurchase }>();

    const asRecord = (tx: unknown) => tx as Record<string, any>;
    /** `tx` with its sale's buyer named as the account `member`. */
    const withBuyer = (tx: Record<string, any>, member: number): Record<string, any> =>
        tx?.Sale ? { ...tx, Sale: { ...tx.Sale, buyer: asMember(member) } } : tx;

    let busy = false;
    let check: { ok: boolean; code?: string; booked?: BookedView } | null = null;

    $: buyerHex = verified.offer.buyerKeyHex;
    $: short = `${buyerHex.slice(0, 8)}…`;
    // A code composed before the buyer's account existed may arrive after it
    // does — their first trade landed from somebody else meanwhile. Then this
    // is an ordinary purchase, and the card says so instead of promising a
    // seat.
    $: buyerRow = $membersList.find((m) => m.keys?.includes(buyerHex));
    // Offline, the account the validators named for the buyer's key
    // (`lib/named.ts`) is the one this card names.
    $: namedBuyer = $offline ? namedByKey(buyerHex) : null;
    /** Offline, what this device reads off the code and the pass it carries,
     *  re-read as what it reads moves: the purchases waiting here, the
     *  ceiling and the last read. */
    const readingNow = (off: boolean, v: VerifiedOffer, ..._moved: unknown[]) => (off ? offlineReading(v) : null);
    $: reading = readingNow($offline, verified, $waitingPurchases, $acceptancePolicy, $networkView);
    $: buyerId = buyerRow?.id ?? reading?.buyer ?? namedBuyer?.member ?? null;
    /** The code as the ledger books it, for the eye only: the buyer's key as
     *  the account it is, where it is one. What is signed is `verified`. */
    $: shownTx = buyerId === null ? asRecord(verified.tx) : withBuyer(asRecord(verified.tx), buyerId);
    /** A member's name, or its address; offline with no list read since the
     *  app opened, the address the validators named for it. */
    $: nameOf = (id: number | null | undefined): string =>
        id === buyerId && id !== null && namedBuyer && $addressOf(id) === null && !$nicknames[id]
            ? (shortAddress(namedBuyer.address) ?? $memberName(id))
            : $memberName(id);
    /** Offline, a key the device cannot match to an account is not said to be
     *  a new one: it may be a member this device was never told about. */
    const unplaced = (key: string) =>
        $_('offers.unplacedKey', { values: { key }, default: `a key this device cannot match to an account (${key})` });
    $: summary = txSummary(shownTx, {
        t: $_,
        nameOf,
        fmt: (n, d) => formatNumber(n, d ?? 2),
        dateOf: $epochDate,
        epoch: $networkView?.epoch,
        coverHorizon: $networkView?.cover_horizon_epochs,
        me: $currentActorId,
        keyName: $offline ? unplaced : undefined,
    });
    /** Why this device will not sign it offline. */
    $: offlineRefusal = reading?.refusal ?? null;
    /** **A purchase this device signed already and keeps**, read again —
     *  with the same pass or another one beside it, which is not part of
     *  what was signed: said so, with no split read now and no second
     *  signature, so what it expected when it signed stays as it was. */
    $: signedAlready = offlineRefusal?.kind === 'held';
    /** Why this device does not count on the buyer's pass, in words. */
    function doubtLine(d: PassDoubt, buyer: string): string {
        switch (d) {
            case 'none':
                return $_('offers.passDoubt.none', { values: { buyer }, default: `${buyer} showed no pass with this code.` });
            case 'unreadable':
                return $_('offers.passDoubt.unreadable', { values: { buyer }, default: `The pass ${buyer} showed cannot be read.` });
            case 'no-set':
                return $_('offers.passDoubt.noSet', {
                    values: { buyer },
                    default: `This device knows no validators to check ${buyer}'s pass against.`,
                });
            case 'too-few':
                return $_('offers.passDoubt.tooFew', {
                    values: { buyer },
                    default: `Validators holding more than a third of the voting power did not sign ${buyer}'s pass.`,
                });
            case 'ended':
                return $_('offers.passDoubt.ended', { values: { buyer }, default: `${buyer}'s pass has ended.` });
            case 'other-chain':
                return $_('offers.passDoubt.otherChain', { values: { buyer }, default: `${buyer}'s pass is for another network.` });
            case 'other-epoch':
                return $_('offers.passDoubt.otherEpoch', {
                    values: { buyer },
                    default: `${buyer}'s pass is not the one this purchase was signed under.`,
                });
            case 'other-key':
                return $_('offers.passDoubt.otherKey', {
                    values: { buyer },
                    default: `${buyer}'s pass does not name the key this purchase was signed with.`,
                });
        }
    }
    /** Said only of a code that carries offline terms: one made while a node
     *  answered is booked as any purchase, and no pass is asked of it. */
    $: doubt = $offline && reading && verified.offer.offline && reading.doubt !== null && !signedAlready ? reading.doubt : null;
    /** How it is expected to be paid: offline, on what the code carries, for
     *  a buyer this device can place (one it cannot is refused, with no
     *  split). A code with no offline terms is covered as far as the buyer's
     *  capacity reaches when the ledger orders it, which this device cannot
     *  read. One signed already shows how it was expected to be paid where
     *  it waits, under Transactions, and nowhere here. */
    $: expectedOf =
        $offline && reading && verified.offer.offline && reading.buyer !== null && !signedAlready
            ? { room: reading.room, coverUntil: reading.coverUntil }
            : null;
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

    // A dry run needs a node: offline there is none to ask.
    onMount(() => {
        if (!$offline) void checkOffer(verified).then((r) => (check = r));
    });

    async function sign() {
        busy = true;
        try {
            if ($offline) {
                const held = holdOffer(verified);
                if (held) dispatch('held', held);
            } else {
                await acceptOffer(verified);
            }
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
            {#if buyerId !== null && $addressOf(buyerId) !== null}
                <MemberChip memberId={buyerId} size={20} />
            {:else if buyerId !== null}
                <span class="named" title={namedBuyer?.address}>{nameOf(buyerId)}</span>
            {:else if $offline}
                {unplaced(short)}
            {:else}
                {$_('requests.newcomer', { values: { key: short }, default: `a new account (${short})` })}
            {/if}
        </span>
        <span class="digest mono">{verified.digestHex.slice(0, 12)}…</span>
    </div>
    {#if buyerId !== null && buyerDefault}<DefaultNote member={buyerId} known={buyerDefault} />{/if}
    <TradeTerms
        showDue={false}
        tx={shownTx}
        viewer={$currentActorId === null ? null : asMember($currentActorId)}
        booked={check?.booked ?? null}
        payment={!$offline || expectedOf !== null}
        expected={expectedOf}
    />
    {#if doubt !== null}
        <p class="paid-later">{doubtLine(doubt, buyerId !== null ? nameOf(buyerId) : unplaced(short))}</p>
    {:else if $offline && !verified.offer.offline && !signedAlready}
        <p class="paid-later">
            {$_('offers.offlineNoTerms', {
                default: "This code was made while a node answered: the community covers it as far as the buyer's capacity reaches when the ledger orders it, and the rest is an IOU you hold alone.",
            })}
        </p>
    {/if}
    <!-- Two instances rather than one with a conditional body: a member's
         case has nothing to fold, and an expander over an empty detail is a
         control that does nothing. -->
    {#if buyerId !== null}
        <Explain
            tone="notice"
            icon="info"
            summary={$_('offers.member', { default: 'They are a member already, so this is paid like any other purchase.' })}
        />
    {:else if !$offline}
        <!-- Offline a key nobody named is refused below, and whether it is a
             newcomer is not something this device can know. -->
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
    {#if $offline}
        <!-- Offline: what signing does instead, or why it will not; and a
             purchase signed already, which is no fault, said as a notice. -->
        {#if offlineRefusal && signedAlready}
            <Explain tone="notice" icon="pending" summary={holdRefusalMessage(offlineRefusal)} />
        {:else if offlineRefusal}
            <p class="invalid" role="alert">{holdRefusalMessage(offlineRefusal)}</p>
        {:else}
            <Explain
                tone="notice"
                icon="wifi_off"
                summary={$_('offers.offlineSign', {
                    default: 'No node is answering: signing keeps it on this device, and it is sent when a node answers.',
                })}
            />
            {#if reading?.sellerUnchecked}
                <Explain
                    tone="notice"
                    icon="help"
                    summary={$_('offers.offlineUnchecked', {
                        default:
                            'This device holds no pass of yours that is still good, so it cannot tell whether your account waits to be retired. If it is retired before this purchase reaches the ledger, the ledger refuses it.',
                    })}
                />
            {/if}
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
        <Button variant="raised" disabled={busy || noSeat || offlineRefusal !== null} onclick={sign}>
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
    .named {
        font-weight: 500;
    }
    .paid-later {
        margin: 0;
        font-size: 0.85rem;
        line-height: 1.45;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .invalid {
        margin: 0;
        font-size: 0.85rem;
        color: var(--mdc-theme-error, #d32f2f);
    }
</style>
