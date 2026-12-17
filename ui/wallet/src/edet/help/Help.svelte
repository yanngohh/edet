<script lang="ts">
    /**
     * **Help**: the wallet's words (`Glossary`), the tour again, and the
     * version. Nothing here is a choice; Settings holds those.
     */
    import { _ } from 'svelte-i18n';
    import Button, { Label } from '@smui/button';

    import { lsRemove } from '../../common/safeStorage';
    import { replayTour } from '../../common/onboardingStore';
    import Glossary from './Glossary.svelte';

    function onReplayTour(): void {
        // Clear the persisted "seen" flag and flip the shared onboarding store
        // to the tour step through its replay entry: `App.svelte` starts the
        // tour from there as on a first run, and returns straight to the app
        // when it ends instead of re-entering the wizard.
        lsRemove('edet-tour-seen');
        replayTour();
    }
</script>

<div class="help-container flex-column">
    <div class="help-card">
        <div class="settings-section">
            <Glossary />
        </div>

        <div class="settings-section flex-column">
            <span class="setting-label">{$_('help.tour.title', { default: 'Tour' })}</span>
            <p class="description">
                {$_('help.tour.description', { default: "Replay the introduction tour if you'd like a refresher." })}
            </p>
            <div class="button-stack">
                <Button variant="outlined" onclick={onReplayTour}>
                    <Label>{$_('help.tour.replay', { default: 'Replay tour' })}</Label>
                </Button>
            </div>
        </div>

        <div class="settings-section flex-column">
            <span class="setting-label">{$_('help.about.title', { default: 'About' })}</span>
            <!-- svelte-ignore missing-declaration -->
            <p class="description">
                edet {__APP_VERSION__} — {$_('help.about.body', {
                    default: 'a feeless mutual-credit ledger run by your community.',
                })}
            </p>
        </div>
    </div>
</div>

<style>
    .help-container {
        width: 100%;
        padding: 16px;
        box-sizing: border-box;
        align-items: center;
        max-width: var(--edet-column);
    }
    .help-card {
        width: 100%;
        max-width: 600px;
        display: flex;
        flex-direction: column;
        gap: 16px;
        text-align: left;
    }
    .setting-label {
        font-weight: 600;
        margin-bottom: 8px;
        color: var(--mdc-theme-primary);
        font-size: 1.1rem;
    }
    .description {
        margin: 4px 0 12px 0;
        color: var(--mdc-theme-text-secondary-on-surface);
        line-height: 1.5;
        font-size: 0.95rem;
    }
</style>
