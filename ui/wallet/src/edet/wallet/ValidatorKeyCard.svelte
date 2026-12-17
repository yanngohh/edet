<script lang="ts">
    /**
     * **The key a member's validator signs consensus with: registered, rotated
     * and retired here, minted on the server.**
     *
     * Two keys because they live in different places and fail differently: a
     * consensus key sits on a server and signs a vote every second, a member
     * key signs obligations from a device its holder carries
     * (`Member.consensus_key`). This wallet never holds the first; it signs the
     * member's registration of its PUBLIC half (`SetConsensusKey`), computing
     * the digest itself like every other transition. The registration carries
     * the key's own proof of possession, which the server prints beside the key
     * (`malachite keygen --prove`): a key is registered only by the party that
     * holds it, so one published first cannot be taken by somebody else.
     *
     * A node validates for the member its home declares and signs each height
     * with whichever key it holds that the ledger names there
     * (`engine_context::KeyRing`). So a rotation is: mint the new key beside the
     * running node as `next_validator_key.json`, register it here, and the node
     * switches at the height the ledger names it, without a restart. A node
     * that does not hold the key the ledger names stops counting at that
     * height, which is what the copy has to say before the button does it.
     *
     * Shown in full to a validator, to a member an open proposal would make
     * one, and to a member with a key registered; to anybody else whose
     * standing can pay for the write, as one closed line, since the key has to
     * be registered before a proposal can name them (`ET-VAL-004`).
     */
    import { _ } from 'svelte-i18n';
    import Button, { Label } from '@smui/button';
    import Textfield from '@smui/textfield';

    import Explain from '../../components/Explain.svelte';
    import QrScanner from '../../components/QrScanner.svelte';
    import ScanIconButton from '../../components/ScanIconButton.svelte';
    import { tx } from '../../lib/api';
    import { membersList, networkView } from '../../lib/node';
    import { hexToBytes } from '../../lib/crypto';
    import { send } from '../../lib/submit';
    import { errorStore } from '../../common/errorStore';

    export let member: number;
    /** Whether the member holds voting power now. */
    export let isValidator: boolean;
    /** Whether an open proposal would give them some. */
    export let proposed: boolean;
    /** The key the ledger registers for them, hex, or null. */
    export let registeredKey: string | null;

    let keyStr = '';
    let proofStr = '';
    let scanning = false;
    let busy = false;
    $: compact = registeredKey === null && !isValidator && !proposed;

    /** What the server needs to print the proof: this ledger and this account. */
    $: chain = $networkView?.chain_id ?? '…';
    $: address = $membersList.find((m) => m.id === member)?.address ?? '…';

    async function register(key: number[] | null, proof: number[] | null) {
        busy = true;
        try {
            if (await send(tx.setConsensusKey(member, key, proof))) {
                keyStr = '';
                proofStr = '';
            }
        } finally {
            busy = false;
        }
    }

    /** A scanned key: 64 hex, however the server's QR spells it. */
    function onScanned(e: CustomEvent<string>) {
        scanning = false;
        const hex = e.detail.trim().toLowerCase().replace(/^0x/, '');
        if (/^[0-9a-f]{64}$/.test(hex)) keyStr = hex;
        else errorStore.pushError($_('validatorKey.badKey', { default: 'Enter the 64-character public key created on your validator server.' }));
    }

    function registerTyped() {
        const hex = keyStr.trim().toLowerCase();
        if (!/^[0-9a-f]{64}$/.test(hex)) {
            errorStore.pushError(
                $_('validatorKey.badKey', {
                    default: 'Enter the 64-character public key created on your validator server.',
                }),
            );
            return;
        }
        if (hex === registeredKey) {
            errorStore.pushError($_('validatorKey.sameKey', { default: 'That key is the one already registered.' }));
            return;
        }
        const proof = proofStr.trim().toLowerCase();
        if (!/^[0-9a-f]{128}$/.test(proof)) {
            errorStore.pushError(
                $_('validatorKey.badProof', {
                    default: 'Enter the 128-character proof the server printed beside the key.',
                }),
            );
            return;
        }
        void register(Array.from(hexToBytes(hex)), Array.from(hexToBytes(proof)));
    }
</script>

<div class="role-card settings-section">
    {#if compact}
        <span class="role-title">{$_('validatorKey.titleRun', { default: 'Run a validator' })}</span>
        <Explain
            term="validator"
            tone="plain"
            summary={$_('validatorKey.runSummary', {
                default: 'Asked to run a validator for this community? Register its key here.',
            })}
        >
            {$_('validatorKey.runBody', {
                default:
                    'A validator is a server that orders the ledger, and the community admits one by more than two thirds of the seed. Its consensus key is created on that server, never in this wallet, and registered here, with the proof the server prints beside it, before a proposal can name you. Registering is a write the ledger bills like any other.',
            })}
            <div class="form-stack">
                <div class="key-row">
                    <Textfield
                        bind:value={keyStr}
                        label={$_('validatorKey.keyLabel', { default: 'Consensus public key (hex)' })}
                        style="flex: 1; min-width: 0;"
                    />
                    <ScanIconButton
                        label={$_('validatorKey.scan', { default: 'Scan the key' })}
                        disabled={busy}
                        on:click={() => (scanning = true)}
                    />
                </div>
{#if keyStr.trim() !== ''}
    <!-- The whole key, wrapped: the field is one line and shows about forty of
         the sixty-four, and a member registering a validator's key reads back
         what they are about to register. -->
    <code class="key readback">{keyStr.trim().toLowerCase()}</code>
{/if}
                <Textfield
                    bind:value={proofStr}
                    label={$_('validatorKey.proofLabel', { default: 'Proof of possession (hex)' })}
                    style="width: 100%;"
                />
                <p class="role-line">
                    {$_('validatorKey.proveWith', {
                        values: { chain, address },
                        default: `On the server, run malachite keygen with --prove --chain-id ${chain} --member ${address}: it prints the key and its proof.`,
                    })}
                </p>
                <div class="button-stack">
                <Button variant="outlined" disabled={busy} onclick={registerTyped}>
                    <Label>{$_('validatorKey.register', { default: 'Register' })}</Label>
                </Button>
                </div>
            </div>
        </Explain>
    {:else}
        <span class="role-title">{$_('validatorKey.title', { default: 'Your validator key' })}</span>
        {#if registeredKey !== null}
            <span class="role-line">
                {$_('validatorKey.registered', { default: 'Registered consensus key:' })}
                <code class="key">{registeredKey}</code>
            </span>
            <Explain
                term="validator"
                tone="plain"
                summary={$_('validatorKey.signsSummary', {
                    default: 'Your validator signs with this key — never the key in this wallet.',
                })}
            >
                {$_('validatorKey.rotateBody', {
                    default:
                        'To rotate it, create the new key on the server of your running node, leaving the current one in place, then register its public half here with the proof the server prints beside it. Your node signs with it from the height the ledger names it, without a restart. A node that does not hold the key the ledger names stops voting at that height, until it does.',
                })}
            </Explain>
        {/if}
        {#if proposed && !isValidator}
            <Explain
                tone="notice"
                icon="warning"
                summary={$_('validatorKey.proposedSummary', {
                    default: 'A proposal would give you voting power: have your node running before it passes.',
                })}
            >
                {$_('validatorKey.proposedBody', {
                    values: { member },
                    default: `Your node votes from the height the proposal passes. Set it up for member ${member} with the key registered here, and let it sync. The ledger cannot see whether it is running, and power granted to a node that is not is a vote nobody casts.`,
                })}
            </Explain>
        {/if}
        <div class="form-stack">
            <div class="key-row">
                <Textfield
                    bind:value={keyStr}
                    label={$_('validatorKey.keyLabel', { default: 'Consensus public key (hex)' })}
                    style="flex: 1; min-width: 0;"
                />
                <ScanIconButton
                    label={$_('validatorKey.scan', { default: 'Scan the key' })}
                    disabled={busy}
                    on:click={() => (scanning = true)}
                />
            </div>
{#if keyStr.trim() !== ''}
    <!-- The whole key, wrapped: the field is one line and shows about forty of
         the sixty-four, and a member registering a validator's key reads back
         what they are about to register. -->
    <code class="key readback">{keyStr.trim().toLowerCase()}</code>
{/if}
            <Textfield
                bind:value={proofStr}
                label={$_('validatorKey.proofLabel', { default: 'Proof of possession (hex)' })}
                style="width: 100%;"
            />
            <p class="role-line">
                {$_('validatorKey.proveWith', {
                    values: { chain, address },
                    default: `On the server, run malachite keygen with --prove --chain-id ${chain} --member ${address}: it prints the key and its proof.`,
                })}
            </p>
            <div class="button-stack">
            <Button variant="outlined" disabled={busy} onclick={registerTyped}>
                <Label>
                    {registeredKey === null
                        ? $_('validatorKey.register', { default: 'Register' })
                        : $_('validatorKey.rotate', { default: 'Rotate' })}
                </Label>
            </Button>
            {#if registeredKey !== null && !isValidator}
                <Button variant="outlined" disabled={busy} onclick={() => register(null, null)}>
                    <Label>{$_('validatorKey.retire', { default: 'Retire the key' })}</Label>
                </Button>
            {/if}
            </div>
        </div>
    {/if}
</div>

{#if scanning}
    <QrScanner
        title={$_('validatorKey.scan', { default: 'Scan the key' })}
        on:scanned={onScanned}
        on:close={() => (scanning = false)}
    />
{/if}

<style>
    .key-row {
        display: flex;
        align-items: flex-end;
        gap: 2px;
    }
    .role-card {
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .role-title {
        font-weight: 600;
        font-size: 1.1rem;
        color: var(--mdc-theme-primary);
    }
    .role-line {
        font-size: 0.9rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .key {
        overflow-wrap: anywhere;
        font-size: 0.8rem;
    }
    .readback {
        font-family: monospace;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
</style>
