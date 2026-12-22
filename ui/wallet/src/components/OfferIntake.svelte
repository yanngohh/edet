<script lang="ts">
    /**
     * Where a seller takes in a buyer's code: the field with the camera
     * beside it, or the code's text pasted in. Each code is parsed and checked here (`lib/offer.ts`) before
     * it is shown for review, so what the card renders is what the buyer
     * signed; a code that fails says why and is dropped.
     *
     * **A recovery request comes in here too, and only here** (`lib/recovery.ts`):
     * a ledger frozen for good is re-founded on its seed members' signatures,
     * and nothing in the app offers that. The card shows while the request is
     * on screen and keeps nothing once dismissed; the field's own words stay
     * the seller's.
     *
     * **A member's code comes in here too while no node answers**
     * (`lib/offline.ts`): checked against the window by the clock rather than
     * the last epoch read, signed on the same card, and shown back as the
     * signed code (`SignedCodePanel`) once the card has kept it.
     */
    import { _ } from 'svelte-i18n';
    import Explain from './Explain.svelte';
    import Button, { Label } from '@smui/button';
    import Textfield from '@smui/textfield';

    import QrScanner from './QrScanner.svelte';
    import ScanIconButton from './ScanIconButton.svelte';
    import ScannedOfferCard from './ScannedOfferCard.svelte';
    import SignedCodePanel from './SignedCodePanel.svelte';
    import RecoveryRequestCard from './RecoveryRequestCard.svelte';
    import { addScannedOffer, dropScannedOffer, parseOffer, scannedOffers, verifyOffer, type OfferProblem } from '../lib/offer';
    import { estimatedEpoch, offline } from '../lib/offline';
    import type { WaitingPurchase } from '../lib/cosigned';
    import { parseRecoveryRequest, recoveryRequest } from '../lib/recovery';
    import { myMember, networkView } from '../lib/node';
    import { currentActorId, heldSecret } from '../lib/actors';
    import { chainIdOrReport } from '../lib/submit';
    import { bytesToHex, derivePublicKey } from '../lib/crypto';
    import { errorStore } from '../common/errorStore';

    let scanning = false;
    let text = '';
    /** The purchase the card just kept offline, shown back as its signed code. */
    let held: WaitingPurchase | null = null;

    function onHeld(w: WaitingPurchase) {
        held = w;
        dropScannedOffer(w.digestHex);
    }

    $: me = $currentActorId;

    function problemText(p: OfferProblem): string {
        switch (p) {
            case 'chain':
                return $_('offers.chain', { default: 'This code was signed for a different network.' });
            case 'signature':
                return $_('offers.signature', {
                    default: 'The signature on this code does not match what it says. Nothing was signed.',
                });
            case 'not-for-me':
                return $_('offers.notForMe', { default: 'This code names a different seller.' });
            case 'expired':
                return $_('offers.expired', { default: 'This code has expired. Ask the buyer for a new one.' });
            case 'too-long':
                return $_('offers.tooLong', {
                    default: 'This code stays open longer than the ledger accepts, so it cannot be recorded. If a new day has just begun on the ledger, try again in a moment; otherwise ask the buyer for a new one.',
                });
        }
    }

    function take(raw: string) {
        const req = parseRecoveryRequest(raw);
        if (req) {
            recoveryRequest.set(req);
            text = '';
            return;
        }
        const offer = parseOffer(raw);
        if (!offer) {
            errorStore.pushError(
                /^\s*edet:\/\/recovery\?/i.test(raw)
                    ? $_('recovery.badCode', {
                          default: 'That recovery request cannot be read whole. Ask whoever sent it for the code again.',
                      })
                    : $_('offers.badCode', { default: 'That is not a buyer’s code.' }),
            );
            return;
        }
        const chainId = chainIdOrReport();
        if (chainId === null) return;
        const secret = me === null ? null : heldSecret(me);
        const keyHex = secret ? bytesToHex(Uint8Array.from(derivePublicKey(secret))) : '';
        // Every key that names this member, the ones a rotation retired too: a
        // buyer names the seller by the key it was seated with after one.
        const keys = me !== null && $myMember?.id === me ? [...($myMember.keys ?? []), ...($myMember.retired_keys ?? [])] : [];
        // Offline the epoch last read may be days old: the window is judged by
        // the clock (`lib/offline.ts::estimatedEpoch`).
        const epoch = $offline && $networkView ? estimatedEpoch($networkView) : $networkView?.epoch;
        const r = verifyOffer(offer, { chainId, epoch, me: { member: me, keyHex, keys } });
        if (!r.ok) {
            errorStore.pushError(problemText(r.problem));
            return;
        }
        addScannedOffer(r.verified);
        text = '';
    }
</script>

<div class="intake">
    <Explain
        summary={$_('offers.introSummary', {
            default: 'A buyer with no account yet, or any buyer while no node answers, may show you a code: take it in here.',
        })}
    >
        {$_('offers.intro', {
            default:
                "Their purchase arrives here when they scanned your QR, or as a code they show you. It is already signed; your signature records the purchase, and creates their account if they have none. Signed while no node answers, it waits on this device and is sent once one does; it names no arbitration panel, and the community covers it as far as the buyer's pass reaches only if it reaches the ledger within the pass's cover window: past that, it is an IOU you hold.",
        })}
    </Explain>
    <div class="paste">
        <div class="code-row">
            <Textfield
                disabled={me === null}
                label={$_('offers.pasteLabel', { default: 'Buyer’s code' })}
                bind:value={text}
                style="flex: 1; min-width: 0;"
                input$spellcheck="false"
                input$autocapitalize="off"
            />
            <ScanIconButton
                label={$_('offers.scan', { default: 'Scan a buyer’s code' })}
                disabled={me === null}
                on:click={() => (scanning = true)}
            />
        </div>
        {#if text.trim()}
            <div class="button-stack">
                <Button variant="raised" onclick={() => take(text)}>
                    <Label>{$_('offers.add', { default: 'Add' })}</Label>
                </Button>
            </div>
        {/if}
    </div>
    {#if $recoveryRequest}
        <!-- Keyed, so a request scanned over another starts its card afresh. -->
        {#key $recoveryRequest}
            <RecoveryRequestCard request={$recoveryRequest} />
        {/key}
    {/if}
    {#if held}
        <SignedCodePanel code={held.code} on:done={() => (held = null)} />
    {/if}
    {#each $scannedOffers as v (v.digestHex)}
        <ScannedOfferCard verified={v} on:held={(e) => onHeld(e.detail)} />
    {/each}
</div>

{#if scanning}
    <QrScanner
        title={$_('offers.scan', { default: 'Scan a buyer’s code' })}
        on:scanned={(e) => {
            scanning = false;
            take(e.detail);
        }}
        on:close={() => (scanning = false)}
    />
{/if}

<style>
    .intake {
        display: flex;
        flex-direction: column;
        gap: 10px;
    }
    .paste {
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .code-row {
        display: flex;
        align-items: flex-end;
        gap: 2px;
    }
</style>
