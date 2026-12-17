<script lang="ts">
    /**
     * The wallet of a key that exists and has never traded.
     *
     * **This screen is the whole of what "not seated yet" means, and it is a
     * wallet rather than a notice.** The device holds a key; the ledger holds
     * no row for it, because a row is seated by the first bonded trade that
     * names the key (§Medium). What is true meanwhile is that the quantities
     * are zero and the key is ready to trade, so those are what it shows.
     *
     * The first trade can start on either side. Buying: the holder records a
     * purchase under Transactions and shows the seller the code it produces
     * (`lib/offer.ts`), since a key cannot open a pool entry. Selling: a
     * member records a purchase naming this key, and the pool holds that for
     * the key to co-sign. That offer is read off the poll loop by key
     * (`node.ts::pollKeyed`), the same loop that notices the seat land and
     * adopts the identity wherever the app is open; this screen says that one
     * is waiting and Requests is where it is read and signed, the one place
     * every signature is asked for, since the first trade is the only one this
     * page would ever hold.
     *
     * It carries the same `data-tour` anchors as the seated wallet, because
     * the tour runs immediately after key creation and is the reason this
     * screen exists at all: a tour of an empty-state message teaches nothing.
     */
    import { _ } from 'svelte-i18n';
    import CircularProgress from '@smui/circular-progress';
    import { Icon } from '@smui/common';

    import QrCodeDisplay from '../../components/QrCodeDisplay.svelte';
    import StatCard from '../../components/StatCard.svelte';
    import Explain from '../../components/Explain.svelte';
    import { networkView, pendingView } from '../../lib/node';
    import { pendingIdentity } from '../../lib/actors';
    import { buildAdmitQrPayload } from '../../lib/invite';
    import { copyText, formatDebt } from '../../lib/display';
    import { formatNumber } from '../../common/functions';
    import { bytesToHex, derivePublicKey } from '../../lib/crypto';
    import { errorStore } from '../../common/errorStore';

    $: keyHex = $pendingIdentity ? bytesToHex(Uint8Array.from(derivePublicKey($pendingIdentity))) : '';
    /** A trade a member opened naming this key, waiting for its signature. */
    $: offered = $pendingView?.awaiting_me?.[0] ?? null;
    $: net = $networkView;
    // Same fallback the wizard used: a bare key link before the node has
    // named its chain, so the QR is never blank while the view loads.
    $: qrPayload = keyHex
        ? net?.chain_id
            ? buildAdmitQrPayload(net.chain_id, keyHex)
            : `edet://join?k=${keyHex}`
        : '';

    async function copyKey() {
        if (await copyText(keyHex)) {
            errorStore.pushError($_('common.copied', { default: 'Copied to clipboard' }), 'warning');
        }
    }
</script>

<div class="flex-column main-container">
    <div class="wallet-header" data-tour="wallet-header">
        <div class="key-glyph" aria-hidden="true">
            <i class="material-icons">vpn_key</i>
        </div>
        <div class="wallet-id flex-column">
            <!-- Named by its short form, as the seated wallet is by its address:
                 the key is what this wallet is, and the row below holds all of it. -->
            <span class="wallet-name">{keyHex.slice(0, 8)}…{keyHex.slice(-4)}</span>
            <span class="badges">
                <span class="pill pending">{$_('pendingWallet.pill', { default: 'no account yet' })}</span>
            </span>
        </div>
        <!-- A row of its own, as the seated wallet's address is: the key is
             64 characters and the column beside the glyph cannot hold it. -->
        <span class="wallet-address">
            <code>{keyHex}</code>
            <button
                type="button"
                class="copy-btn"
                aria-label={$_('common.copy', { default: 'Copy' })}
                title={$_('common.copy', { default: 'Copy' })}
                on:click={copyKey}
            >
                <i class="material-icons" aria-hidden="true">content_copy</i>
            </button>
        </span>
        <div class="wallet-qr" data-tour="wallet-qr">
            <QrCodeDisplay value={qrPayload} size={160} />
            <span class="qr-hint">{$_('pendingWallet.qrHint', { default: 'Selling? Have the buyer scan this.' })}</span>
        </div>
    </div>

    <!-- The seated wallet's banner for an account nobody backs, with this
         state's own sentence. -->
    <div class="bootstrap-banner flex-row">
        <Icon class="material-icons bootstrap-banner-icon">stars</Icon>
        <div class="bootstrap-banner-text">
            <Explain
                term="account"
                tone="plain"
                summary={$_('pendingWallet.summary', {
                    default: 'Nobody admits you here — your first trade creates your account, and the simplest is selling to a member who can pay you.',
                })}
            >
                {$_('pendingWallet.body', {
                    default:
                        "Selling is the simplest way in: the buyer scans this key and records the purchase, which comes back here for your signature, and you are paid at once as far as their negative debt and the community cover it, and with an IOU they owe you for the rest. Buying works too, and leaves you owing: record the purchase under Transactions; scanning the seller's QR sends it to their app, and a code you can show them is kept in case. Their signature opens your account and records the purchase at once. An account that holds nothing for a year — no trade in it, nothing owed, no standing — is retired, and your next trade opens a new one at the same address.",
                })}
            </Explain>
        </div>
    </div>

    {#if offered?.corridor}
        <!-- A payment from another community, opened by the node on that
             community's evidence: nobody here recorded it and nobody invited
             it, so no inviter is named. -->
        <Explain
            tone="notice"
            icon="info"
            summary={$_('pendingWallet.mirrorSummary', {
                default: 'A payment from another community is waiting for your signature.',
            })}
        >
            {$_('pendingWallet.mirrorBody', {
                default:
                    'Signing it creates your account here and records the payment, the corridor to that community being the other side of it. Read it under Requests first.',
            })}
        </Explain>
    {:else if offered}
        <!-- Said here, read and signed under Requests: the obligation is read
             with its terms where every other one is. -->
        <Explain
            tone="notice"
            icon="info"
            summary={$_('pendingWallet.offeredSummary', { default: 'A member recorded a trade with your key.' })}
        >
            {$_('pendingWallet.offeredBody', {
                default:
                    'Signing it is what creates your account — read it first: it is an obligation, not a formality.',
            })}
        </Explain>
    {:else}
        <div class="awaiting">
            <CircularProgress style="height: 24px; width: 24px; flex-shrink: 0;" indeterminate />
            <span>{$_('pendingWallet.awaiting', { default: 'No trade yet. Have a buyer scan your key, or record a purchase under Transactions.' })}</span>
        </div>
    {/if}

    <!--
        Zeroes, and they are the true figures rather than placeholders: a key
        with no incident stakes has a capacity of zero by definition, which is
        the same number the seated wallet would show on its first day.
    -->
    <div class="metrics-grid" data-tour="wallet-metrics" data-loaded="true">
        <!-- The seated wallet's one signed figure, at its first day's value. -->
        <StatCard
            term="debt"
            label={$_('myWallet.debt', { default: 'Debt' })}
            value={formatDebt(formatNumber, 0, 0, false)}
            icon="payments"
            help={$_('pendingWallet.debtHelp', {
                default:
                    'Nothing yet — this key has never traded. Above zero your debt is what you owe; below zero it is a negative debt: what you were paid for what you sold and have not yet spent, which the community owes you.',
            })}
        />
        <StatCard
            term="capacity"
            label={$_('myWallet.capacity', { default: 'Capacity' })}
            value={formatNumber(0)}
            icon="speed"
            help={$_('pendingWallet.capacityHelp', {
                default:
                    "How much more of a purchase the community will cover for you. Zero until you have standing: another member's payment that pays down what you owe is what builds it.",
            })}
        />
        <StatCard
            term="newcomer"
            label={$_('myWallet.newcomers', { default: 'Newcomers you can bring in' })}
            value="0"
            icon="person_add"
            tone="warn"
            help={$_('myWallet.newcomersHelp', {
                default: "How many more people your standing can bring into the ledger — plus, once your own standing carries no more, the ones the members who owe you carry for you, at most one each. Bringing somebody in sets a small part of your standing, or of that member's, aside for as long as their account exists — it is not a fee, nobody receives it, and unlike a bond it does not come back the next day. More standing opens more; negative debt you hold brings nobody in.",
            })}
        />
    </div>
</div>

<style>
    .main-container {
        width: 100%;
        margin: 0;
        padding: 16px;
        box-sizing: border-box;
        gap: 16px;
        max-width: var(--edet-column);
    }
    .wallet-header {
        display: flex;
        align-items: center;
        gap: 16px;
        padding: 16px;
        border-radius: 12px;
        background: var(--mdc-theme-surface, #fff);
        border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
        flex-wrap: wrap;
    }
    :global(.dark-theme) .wallet-header {
        background: #1e1e1e;
        border-color: rgba(255, 255, 255, 0.1);
    }
    .key-glyph {
        width: 64px;
        height: 64px;
        border-radius: 50%;
        display: flex;
        align-items: center;
        justify-content: center;
        background: var(--mdc-theme-surface, #eee);
        border: 1px dashed var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.3));
    }
    .wallet-id {
        gap: 4px;
        min-width: 0;
    }
    .wallet-name {
        font-size: 1.3rem;
        font-weight: 600;
    }
    .wallet-address {
        flex-basis: 100%;
        display: flex;
        align-items: center;
        gap: 4px;
        min-width: 0;
    }
    .wallet-address code {
        font-family: monospace;
        font-size: min(0.8rem, 2.8vw);
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        /* 64 characters do not fit one line at a phone's width: they wrap. */
        overflow-wrap: anywhere;
    }
    .copy-btn {
        background: none;
        border: none;
        padding: 2px;
        cursor: pointer;
        color: var(--mdc-theme-text-secondary-on-surface, #999);
        display: inline-flex;
        flex-shrink: 0;
    }
    .copy-btn:hover {
        color: var(--mdc-theme-primary);
    }
    .copy-btn .material-icons {
        font-size: 16px;
    }
    .badges {
        margin-top: 6px;
        display: flex;
        gap: 6px;
        flex-wrap: wrap;
    }
    .pill {
        font-size: 0.72rem;
        padding: 2px 10px;
        border-radius: 999px;
        border: 1px solid currentColor;
    }
    .pill.pending {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    /* A row of its own, centred, as on the seated wallet. */
    .wallet-qr {
        flex-basis: 100%;
        display: flex;
        flex-direction: column;
        align-items: center;
        gap: 6px;
    }
    .wallet-qr .qr-hint {
        max-width: 200px;
    }
    .qr-hint {
        font-size: 0.75rem;
        text-align: center;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        line-height: 1.35;
    }
    .bootstrap-banner {
        align-items: center;
        gap: 8px;
        padding: 8px 12px;
        background: rgba(76, 175, 80, 0.08);
        border-left: 3px solid rgba(76, 175, 80, 0.5);
        border-radius: 0 4px 4px 0;
        font-size: 0.85rem;
        color: #2e7d32;
    }
    :global(.bootstrap-banner-icon) {
        font-size: 20px !important;
        width: 20px;
        height: 20px;
        color: #43a047;
    }
    .bootstrap-banner-text {
        line-height: 1.4;
        flex: 1 1 auto;
        min-width: 0;
    }
    :global(.dark-theme) .bootstrap-banner {
        background: rgba(76, 175, 80, 0.12);
        border-left-color: #81c784;
        color: #a5d6a7;
    }
    :global(.dark-theme) :global(.bootstrap-banner-icon) {
        color: #81c784;
    }
    .awaiting {
        display: flex;
        align-items: center;
        gap: 10px;
        font-size: 0.9rem;
        opacity: 0.85;
    }
    .metrics-grid {
        display: grid;
        grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
        gap: 12px;
    }
</style>
