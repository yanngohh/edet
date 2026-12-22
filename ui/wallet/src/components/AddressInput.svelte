<script lang="ts">
    /**
     * Counterparty picker, production-shaped: type/paste a wallet address
     * (or raw public key) or scan its QR — never a member dropdown. The
     * input resolves against the node (`/whois`) and exposes the member id
     * through `value`; a chip confirms who it resolved to.
     *
     * With `newcomers`, a PUBLIC KEY the ledger does not know is not an error
     * but a party in its own right (`{ Key }` on `party`): an
     * account is seated by the first bonded trade that names its key, so a key
     * `/whois` answers `null` for is somebody who is about to exist — and the
     * only screens that should offer it are the ones whose transaction can
     * actually seat them. An ADDRESS is never treated this way: it is a hash
     * of a key, so it cannot be signed with, and a stray one would silently
     * become an unsignable transaction.
     *
     * **The party is a vouched figure** (`confirmed`): an address resolves to a
     * member only on what validators holding more than a third of the power
     * attested, never on the reading node's word (`lib/resolve.ts::Lookup`),
     * and a "nobody" seats a newcomer only when confirmed the same way. A code
     * that carries the seller's key names them by that key where this device
     * cannot ask.
     *
     * **Offline** (`lib/offline.ts`) the lookup asks nobody: an address
     * resolves to an account the validators named to this device before
     * (`lib/named.ts`), and anything else is refused in one sentence — a
     * newcomer too, since the ledger cannot be asked whether anybody holds
     * the key.
     */
    import { _ } from 'svelte-i18n';
    import { createEventDispatcher } from 'svelte';
    import Textfield from '@smui/textfield';
    import QrScanner from './QrScanner.svelte';
    import ScanIconButton from './ScanIconButton.svelte';
    import MemberChip from './MemberChip.svelte';
    import AnchorOffer from './AnchorOffer.svelte';
    import { classifyAddressInput, resolveCounterparty } from '../lib/resolve';
    import { parsePayInput, payeeKeyHex, payKeyMatchesAddress, type Invite, type PayInput } from '../lib/invite';
    import { hexToBytes } from '../lib/crypto';
    import * as api from '../lib/api';
    import { get } from 'svelte/store';
    import { customChainId, customValidatorSet, networkId } from '../lib/node';
    import { declaredChainId, declaredSetAnchor } from '../lib/networks';
    import { offerAnchor, takeOfferedAnchor, type AnchorReplaces } from '../lib/vouch';
    import { offline } from '../lib/offline';

    /** Resolved member id (null until a valid, known address is entered). */
    export let value: number | null = null;
    /**
     * The same answer as a PARTY: `{ Member }` for a member, `{ Key }` for a
     * newcomer when `newcomers` is on. Callers that only ever name members can
     * keep reading `value` and ignore this.
     */
    export let party: api.Party | null = null;
    /**
     * Whether `party` is a figure the validators (or the code's own key, which
     * the address derives from) named, rather than a reading node's word alone.
     * False while nothing is resolved. A screen that signs for the party
     * refuses and disables its button on false.
     */
    export let confirmed = false;
    export let label: string = '';
    /** Member ids this input refuses (e.g. yourself). */
    export let exclude: number[] = [];
    /** Accept an unknown public key as a party the transaction will seat. */
    export let newcomers = false;
    /**
     * Accept a raw public key as the party WITHOUT looking it up. A device
     * with no seated identity cannot ask the node whose key it is, and the
     * transaction names the holder by key exactly as well: nothing is claimed
     * about the key here, and the holder's own signature is what completes
     * the trade.
     */
    export let byKey = false;
    /**
     * The seller's invitation, when the input was their "pay me" QR rather
     * than a bare address (`lib/invite.ts`). Only a buyer with no account
     * uses it; everyone else reads `value` and ignores this.
     */
    export let invite: Invite | null = null;
    /**
     * A "pay me" QR minted on ANOTHER chain than the one this device signs for,
     * as parsed, or null. Its address means nothing to this ledger, so it is not
     * looked up here: the screen decides what to do with it (pay through a
     * corridor when this ledger has one open to that chain, `lib/corridor.ts`).
     * Only for the screens that can: the others read it as an unknown address.
     */
    export let foreign: PayInput | null = null;
    /** Whether this screen routes such a code (`foreign`). Off, a code from
     *  another chain is an address this ledger does not know, as it always was. */
    export let acceptForeign = false;

    /**
     * Emitted once, when a SCANNED code resolves to a member — never when one
     * is typed or pasted. A scan is a completed choice: the member pointed a
     * camera at one person and it decoded. Typing is not, since every
     * intermediate string resolves too.
     */
    const dispatch = createEventDispatcher<{ scanned: number }>();

    let text = '';
    let scanning = false;
    /**
     * The exact string the scanner handed over, held until its own resolve
     * lands. Comparing the raw input against it is what separates "this
     * resolve came from the camera" from "the member typed the last character
     * of the same address" — `resolve` rewrites its argument on the way
     * through, so the comparison has to be against the untouched one.
     */
    let scannedText: string | null = null;
    let state:
        | 'empty'
        | 'resolving'
        | 'resolved'
        | 'newcomer'
        | 'byKey'
        | 'unknown'
        | 'unreachable'
        | 'unconfirmed'
        | 'offline'
        | 'pastList'
        | 'invalid'
        | 'mismatch'
        | 'excluded'
        | 'foreign' = 'empty';
    let resolveSeq = 0;
    /**
     * The validator set a pay QR declares, held until the member says whether
     * to use it (`AnchorOffer`): never written on the code's word alone.
     */
    let offeredAnchor: { fingerprint: string; chain: string; replaces: AnchorReplaces } | null = null;

    function acceptAnchor(): void {
        // Asked again as it is written: a set declared or learnt meanwhile wins.
        const o = offeredAnchor;
        offeredAnchor = null;
        if (!o || get(networkId) !== 'custom') return;
        offerAnchor(
            o.chain,
            o.fingerprint,
            declaredChainId(get(networkId), get(customChainId)),
            declaredSetAnchor(get(networkId), get(customValidatorSet)),
            (fingerprint, replaces) => takeOfferedAnchor(fingerprint, replaces, (f) => customValidatorSet.set(f)),
        );
    }

    async function resolve(input: string) {
        const seq = ++resolveSeq;
        const raw = input;
        confirmed = false;
        // A "pay me" QR names an address and may carry an invitation and the
        // seller's key; the address is what resolves, the rest rides along.
        const pay = parsePayInput(input);
        invite = pay?.invite ?? null;
        // The seller's confirmed validator set rides in the same QR as the
        // chain id; a wallet with no set of its own, or one past the age
        // limit, is OFFERED it (`vouch.ts::offerAnchor`), and the member decides.
        offeredAnchor = null;
        if (pay && get(networkId) === 'custom') {
            offerAnchor(
                pay.chainId,
                pay.validatorSet,
                declaredChainId(get(networkId), get(customChainId)),
                declaredSetAnchor(get(networkId), get(customValidatorSet)),
                (fingerprint, replaces) => (offeredAnchor = { fingerprint, chain: pay.chainId ?? '', replaces }),
            );
        }
        // The chain the code was minted on is compared with the one this device
        // signs for; a device with none declared compares nothing.
        const declared = declaredChainId(get(networkId), get(customChainId));
        foreign = acceptForeign && pay && pay.chainId !== null && declared !== null && pay.chainId !== declared ? pay : null;
        if (foreign) {
            invite = null;
            state = 'foreign';
            value = null;
            party = null;
            return;
        }
        // The key the seller is named by: the one their account was seated
        // with where the code carries it (`o=`, after a rotation), which the
        // address derives from and which still reaches the account; else the
        // key the invitation is signed by.
        const payKeyHex = pay?.invite ? payeeKeyHex(pay) : null;
        if (pay) input = pay.address;
        const kind = classifyAddressInput(input).kind;
        if (!input.trim()) {
            state = 'empty';
            value = null;
            party = null;
            return;
        }
        if (kind === 'invalid') {
            state = 'invalid';
            value = null;
            party = null;
            return;
        }
        if (byKey && kind === 'pubkey') {
            state = 'byKey';
            value = null;
            party = api.asKey(Array.from(hexToBytes(classifyAddressInput(input).clean)));
            confirmed = true;
            return;
        }
        if (byKey && payKeyHex) {
            // The seller's QR carried their key, and this device has no
            // account to ask the validators with: the trade names them by key,
            // and the node resolves it to their row. That key is the figure
            // the buyer can trust — it is what the address derives from — so
            // the two halves of the QR must be one person on the chain it
            // names: the address is what the buyer was shown, the key is who
            // the debt would be booked to. No name is shown for it: the page
            // of members is the node's word and no validator attested it.
            if (pay && !payKeyMatchesAddress(pay)) {
                state = 'mismatch';
                value = null;
                party = null;
                invite = null;
                return;
            }
            state = 'byKey';
            value = null;
            party = api.asKey(Array.from(hexToBytes(payKeyHex)));
            confirmed = true;
            return;
        }
        state = 'resolving';
        const r = await resolveCounterparty(input, pay ? payeeKeyHex(pay) : null);
        if (seq !== resolveSeq) return; // superseded by newer input
        // The scan is a completed choice once the code resolved to somebody.
        const announce = (member: number) => {
            if (scannedText !== null && raw.trim() === scannedText) {
                scannedText = null;
                dispatch('scanned', member);
            }
        };
        if (r.kind === 'mismatch') {
            // The code names one address and a key the confirmed row does not hold.
            state = 'mismatch';
            value = null;
            party = null;
            invite = null;
        } else if (r.kind === 'unreachable' || r.kind === 'pastList') {
            // Nobody could say whose this is: not "no member", and not a
            // newcomer either — a key the node could not be asked about may
            // well be a member's. An answer no validator vouched for is that
            // too, never the node's word.
            state = r.kind === 'unreachable' && r.offline ? 'offline' : r.kind === 'unreachable' && r.unconfirmed ? 'unconfirmed' : r.kind;
            value = null;
            party = null;
        } else if (r.kind === 'unknown') {
            // A key nobody holds: a party this trade would seat, where the
            // screen can do that, and an unusable address everywhere else.
            const key = newcomers && kind === 'pubkey' ? classifyAddressInput(input).clean : null;
            state = key ? 'newcomer' : 'unknown';
            value = null;
            party = key ? api.asKey(Array.from(hexToBytes(key))) : null;
            confirmed = key !== null;
        } else if (exclude.includes(r.member)) {
            state = 'excluded';
            value = null;
            party = null;
        } else {
            state = 'resolved';
            value = r.member;
            party = api.asMember(r.member);
            confirmed = r.confirmed;
            announce(r.member);
        }
    }

    // Asked again when the device goes offline or comes back: the answer
    // depends on who can be asked (`lib/resolve.ts::offlineLookup`).
    $: void ($offline, resolve(text));

    function onScanned(e: CustomEvent<string>) {
        scanning = false;
        scannedText = e.detail.trim();
        text = scannedText;
    }

    /**
     * Empty the field, for a caller that has CONSUMED what it resolved to —
     * a beneficiary added to a list, say. Clearing the text re-runs `resolve`,
     * which puts `value`, `party` and `invite` back to their empty state
     * together; nulling them from outside would leave the box still showing
     * an address that has already gone somewhere else.
     */
    export function clear(): void {
        text = '';
    }
</script>

<div class="address-input">
    <div class="address-row">
        <Textfield
            {label}
            bind:value={text}
            style="flex: 1; min-width: 260px;"
            input$spellcheck="false"
            input$autocapitalize="off"
        />
        <ScanIconButton label={$_('addressInput.scan', { default: 'Scan QR code' })} on:click={() => (scanning = true)} />
    </div>
    {#if state === 'resolved' && value !== null}
        <span class="resolved">
            <i class="material-icons" class:ok={confirmed} class:unvouched={!confirmed} aria-hidden="true">{confirmed ? 'check_circle' : 'warning'}</i>
            <MemberChip memberId={value} size={20} />
        </span>
    {:else if state === 'newcomer'}
        <span class="hint new">
            {$_('addressInput.newcomer', {
                default:
                    'Nobody on this ledger holds that key yet — recording this trade is what creates their account. They sign it from their own app.',
            })}
        </span>
    {:else if state === 'byKey'}
        <span class="hint new">
            {$_('addressInput.byKey', {
                default: "Named by this key. It must be a member's, and they sign from their own app.",
            })}
        </span>
    {:else if state === 'resolving'}
        <span class="hint">{$_('addressInput.resolving', { default: 'Looking up…' })}</span>
    {:else if state === 'unknown'}
        <span class="hint bad">{$_('addressInput.unknown', { default: 'No member with this address on your ledger.' })}</span>
    {:else if state === 'unreachable'}
        <span class="hint bad">{$_('addressInput.unreachable', { default: 'This address could not be looked up: the node did not answer. Try again in a moment.' })}</span>
    {:else if state === 'unconfirmed'}
        <span class="hint bad">{$_('addressInput.unconfirmed', { default: 'This address could not be looked up: the validators have not vouched for the node’s answer. Try again in a moment.' })}</span>
    {:else if state === 'offline'}
        <span class="hint bad">{$_('addressInput.offline', { default: 'No node is answering, and the validators have not named this address to this device, so you cannot trade with it until a node answers.' })}</span>
    {:else if state === 'pastList'}
        <span class="hint bad">{$_('addressInput.pastList', { default: 'This address could not be looked up: without an account, this device reads only the first members of the ledger, and it is not among them.' })}</span>
    {:else if state === 'invalid'}
        <span class="hint bad">{$_('addressInput.invalid', { default: 'Not an address (0x + 40 hex) or public key (64 hex).' })}</span>
    {:else if state === 'mismatch'}
        <span class="hint bad">{$_('addressInput.mismatch', { default: 'This code names one address and carries a different key, so it is not used. Ask the seller to show their QR again.' })}</span>
    {:else if state === 'excluded'}
        <span class="hint bad">{$_('addressInput.excluded', { default: 'That address cannot be the counterparty here.' })}</span>
    {/if}
    {#if offeredAnchor}
        <AnchorOffer
            fingerprint={offeredAnchor.fingerprint}
            chain={offeredAnchor.chain}
            stale={offeredAnchor.replaces === 'stale'}
            onAccept={acceptAnchor}
            onDismiss={() => (offeredAnchor = null)}
        />
    {/if}
</div>

{#if scanning}
    <QrScanner on:scanned={onScanned} on:close={() => (scanning = false)} />
{/if}

<style>
    .address-input {
        display: flex;
        flex-direction: column;
        gap: 4px;
        min-width: 0;
    }
    .address-row {
        display: flex;
        align-items: flex-end;
        gap: 2px;
    }
    .resolved {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        font-size: 0.9rem;
    }
    .resolved .ok {
        color: #2e7d32;
        font-size: 18px;
    }
    .resolved .unvouched {
        color: var(--mdc-theme-error, #d32f2f);
        font-size: 18px;
    }
    .hint {
        font-size: 0.8rem;
        color: var(--mdc-theme-text-secondary-on-surface, #888);
    }
    .hint.bad {
        color: var(--mdc-theme-error, #d32f2f);
    }
    .hint.new {
        color: var(--mdc-theme-primary, #1565c0);
    }
</style>
