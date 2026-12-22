<script lang="ts">
    /**
     * **The node on this computer, set up or removed**: listed under Settings
     * only where the app can watch one (`nodeHost.ts::nodeHostSupported`: the
     * desktop app on Linux).
     *
     * Setting up names the systemd service that runs an existing node, and
     * whether it is a system service or one of this account; the app reads the
     * rest off that service's command, and refuses a service that does not run
     * a node it can watch (`node_host.rs::set_up`). It founds no chain, makes
     * no key and changes nothing in the node. Removing it takes the Node
     * section away, after a confirmation that can be cancelled; the node and
     * its service are left as they are.
     */
    import { _ } from 'svelte-i18n';
    import Button, { Label } from '@smui/button';
    import List, { Item, Graphic, Text } from '@smui/list';
    import Textfield from '@smui/textfield';

    import Explain from '../components/Explain.svelte';
    import { SECTION, sectionRequest } from '../lib/nav';
    import { forgetNodeHost, nodeHost, nodeHostSupported, refusalOf, setNodeHost, type NodeScope } from '../lib/nodeHost';

    /** The runbook's unit name: what a validator's service is usually called. */
    let unit = 'edet-node.service';
    let scope: NodeScope = 'system';
    let busy = false;
    let refused = '';
    let askingRemove = false;
    let removeError = '';

    function refusalText(error: unknown): string {
        const { code, detail } = refusalOf(error);
        switch (code) {
            case 'unit-name':
                return $_('settings.node.refused.unitName', {
                    default: "A service's name ends in .service, like edet-node.service.",
                });
            case 'systemctl':
                return $_('node.systemctlSaid', {
                    values: { why: detail },
                    default: `systemctl: ${detail}`,
                });
            case 'not-found':
                return $_('settings.node.refused.notFound', {
                    default: 'systemd knows no service of that name here. It may be a system service, or one of this account: check which.',
                });
            case 'not-node':
                return $_('settings.node.refused.notNode', {
                    default: 'That service does not run a node: its command is not edet-node malachite with options.',
                });
            case 'no-home':
                return $_('settings.node.refused.noHome', { default: "That service's command names no --home." });
            case 'bad-value':
                return $_('settings.node.refused.badValue', {
                    default: "That service's command has a port or a block height that is not a number.",
                });
            case 'no-client-port':
                return $_('settings.node.refused.noClientPort', {
                    default: "That service's command names no --client-port: without one the app cannot ask the node how it is.",
                });
            case 'home':
                return $_('settings.node.refused.home', {
                    values: { home: detail },
                    default: `The node's home, ${detail}, is not a folder this account can see.`,
                });
            default:
                return $_('settings.node.refused.other', {
                    values: { why: detail },
                    default: `Not set up: ${detail}`,
                });
        }
    }

    async function setUp(): Promise<void> {
        busy = true;
        refused = '';
        try {
            await setNodeHost(unit, scope);
        } catch (e) {
            refused = refusalText(e);
        }
        busy = false;
    }

    async function remove(): Promise<void> {
        askingRemove = false;
        removeError = '';
        try {
            await forgetNodeHost();
        } catch (e) {
            const why = e instanceof Error ? e.message : String(e);
            removeError = $_('settings.node.removeFailed', { values: { why }, default: `Not removed: ${why}` });
        }
    }
</script>

{#if $nodeHostSupported}
    <div class="setting-item settings-section flex-column">
        <span class="setting-label">{$_('settings.node.title', { default: 'Node on this computer' })}</span>
        {#if $nodeHost}
            <code class="unit">
                {$nodeHost.scope === 'system'
                    ? $_('node.unitSystem', { values: { unit: $nodeHost.unit }, default: `${$nodeHost.unit}, a system service` })
                    : $_('node.unitUser', { values: { unit: $nodeHost.unit }, default: `${$nodeHost.unit}, a service of this account` })}
            </code>
            <button type="button" class="status-link" on:click={() => sectionRequest.set(SECTION.node)}>
                {$_('settings.node.statusLink', { default: 'What it is doing, its log, start and stop: under Node' })}
                <i class="material-icons" aria-hidden="true">chevron_right</i>
            </button>
            <div class="button-stack">
                <Button variant="outlined" onclick={() => (askingRemove = true)}>
                    <Label>{$_('common.remove', { default: 'Remove' })}</Label>
                </Button>
            </div>
            {#if removeError}
                <p class="refused" role="alert">{removeError}</p>
            {/if}
        {:else}
            <div class="setting-description">
                <Explain
                    tone="plain"
                    summary={$_('settings.node.summary', {
                        default: 'A node you run on this computer can be shown here, and started and stopped.',
                    })}
                >
                    {$_('settings.node.detail', {
                        default: "Name the systemd service that runs it. The app reads the rest off that service's command: the node's home and its ports. It changes nothing in the node, and sets up no chain and no key.",
                    })}
                </Explain>
            </div>
            <div class="form-stack">
                <Textfield label={$_('settings.node.unit', { default: 'Service' })} bind:value={unit} style="width: 100%;" />
                <List class="scope-list">
                    <Item onclick={() => (scope = 'system')} selected={scope === 'system'}>
                        <Graphic class="material-icons">{scope === 'system' ? 'radio_button_checked' : 'radio_button_unchecked'}</Graphic>
                        <Text>{$_('settings.node.system', { default: 'A system service' })}</Text>
                    </Item>
                    <Item onclick={() => (scope = 'user')} selected={scope === 'user'}>
                        <Graphic class="material-icons">{scope === 'user' ? 'radio_button_checked' : 'radio_button_unchecked'}</Graphic>
                        <Text>{$_('settings.node.user', { default: 'A service of this account' })}</Text>
                    </Item>
                </List>
                <div class="button-stack">
                    <Button variant="outlined" onclick={setUp} disabled={busy || unit.trim() === ''}>
                        <Label>{$_('settings.node.set', { default: 'Show this node' })}</Label>
                    </Button>
                </div>
            </div>
            {#if refused}
                <p class="refused" role="alert">{refused}</p>
            {/if}
        {/if}
    </div>
{/if}

{#if askingRemove}
    <div class="lock-overlay" role="alertdialog" aria-modal="true" aria-labelledby="node-remove-title" aria-describedby="node-remove-body">
        <div class="lock-shell">
            <h3 id="node-remove-title" class="lock-title">{$_('settings.node.removeTitle', { default: 'Remove this node from the app?' })}</h3>
            <p id="node-remove-body" class="lock-body">
                {$_('settings.node.removeBody', {
                    default: 'The app stops showing it, and Node leaves the menu. The node and its service are left as they are: running if it runs, stopped if it is stopped.',
                })}
            </p>
            <div class="button-stack">
                <Button variant="outlined" onclick={() => (askingRemove = false)}>
                    <Label>{$_('common.cancel', { default: 'Cancel' })}</Label>
                </Button>
                <Button variant="raised" onclick={remove}>
                    <Label>{$_('common.remove', { default: 'Remove' })}</Label>
                </Button>
            </div>
        </div>
    </div>
{/if}

<style>
    /* The section's own look, as in `Settings.svelte`: a component's styles do
       not reach another's markup. */
    .setting-item {
        margin: 0;
    }
    .setting-label {
        font-weight: 600;
        margin-bottom: 8px;
        color: var(--mdc-theme-primary);
        font-size: 1.1rem;
    }
    .setting-description {
        margin: 4px 0 12px 0;
        color: var(--mdc-theme-text-secondary-on-surface);
        line-height: 1.5;
        font-size: 0.95rem;
    }
    .unit {
        font-family: monospace;
        font-size: 0.85rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        overflow-wrap: anywhere;
    }
    .status-link {
        display: inline-flex;
        align-items: center;
        gap: 2px;
        align-self: flex-start;
        background: none;
        border: none;
        padding: 4px 0;
        margin: 0;
        font: inherit;
        color: var(--mdc-theme-primary);
        cursor: pointer;
    }
    .status-link i {
        font-size: 18px;
    }
    .refused {
        margin: 0;
        font-size: 0.9rem;
        line-height: 1.45;
        color: var(--mdc-theme-error, #d32f2f);
    }
    .lock-overlay {
        position: fixed;
        inset: 0;
        z-index: 6000;
        background: rgba(0, 0, 0, 0.6);
        display: flex;
        align-items: center;
        justify-content: center;
        padding: 16px;
        /* Below the offline ribbon, which is above this layer (`lib/ribbon.ts`). */
        padding-top: calc(16px + var(--edet-ribbon, 0px));
    }
    .lock-shell {
        background: var(--mdc-theme-surface, #fff);
        border-radius: 12px;
        padding: 16px;
        width: min(440px, 100%);
        box-sizing: border-box;
        display: flex;
        flex-direction: column;
        gap: 12px;
    }
    :global(.dark-theme) .lock-shell {
        background: #1e1e1e;
    }
    .lock-title {
        margin: 0;
        color: var(--mdc-theme-primary);
        font-size: 1.1rem;
    }
    .lock-body {
        margin: 0;
        font-weight: 500;
    }
</style>
