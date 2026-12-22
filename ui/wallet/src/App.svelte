<script lang="ts">
    import { _, isLoading, locale } from 'svelte-i18n';
    import { onDestroy, onMount, setContext, tick } from 'svelte';
    import CircularProgress from '@smui/circular-progress';
    import TopAppBar, { Row, Section, AutoAdjust } from '@smui/top-app-bar';
    import IconButton from '@smui/icon-button';
    import Drawer, { AppContent, Content, Header, Subtitle, Title } from '@smui/drawer';
    import List, { Item, Graphic } from '@smui/list';
    import 'material-icons/iconfont/material-icons.css';

    import ErrorSnackBar from './common/ErrorSnackBar.svelte';
    import ProtocolStamp from './components/ProtocolStamp.svelte';
    import { localizationSettings, hasUserConfiguredLocale } from './common/localizationSettings';
    import { lsGet, lsSet } from './common/safeStorage';
    import {
        beginOnboarding,
        completeOnboarding,
        requestRestore,
        markTourSeen,
        advance,
        onboardingActive,
        onboardingState,
        onboardingStep,
        onboardingIsReplay,
        resumeActorChoice,
    } from './common/onboardingStore';

    import { get } from 'svelte/store';
    import { startPolling, stopPolling, nodeUp, firstLoadDone, pendingCount, activeBase, nodeUrlLocked, primeViewerChain, myMember, networkView } from './lib/node';
    import { drawerSections, roleOf, SECTION, sectionRequest } from './lib/nav';
    import { loadNodeHost, nodeHere } from './lib/nodeHost';
    import { startAcceptance, stopAcceptance } from './lib/autosign';
    import { onContradiction } from './lib/confirm';
    import { actorHolds, answerFault, distrust } from './lib/node';
    import { errorStore } from './common/errorStore';
    import { applySystemInsets, startBackground, stopBackground } from './lib/background';
    import { startObscuredNotice } from './lib/obscured';
    import { syncSecureWindow } from './lib/secureWindow';
    import { startRelock } from './lib/relock';
    import { startWaitingNotices, stopWaitingNotices } from './lib/waiting';
    import { startDueNotices, stopDueNotices } from './lib/due';
    import { startSilenceNotices, stopSilenceNotices } from './lib/silence';
    import { keyProof } from './lib/viewer';
    import { clearActor, currentActorId, heldSecret, initActors, pendingIdentity } from './lib/actors';
    import * as api from './lib/api';
    import { memberName } from './lib/display';
    import { sendWaiting, settleOpenOffers } from './lib/submit';
    import { refreshPass } from './lib/pass';
    import { startLastRead } from './lib/offline';
    import { readAsOf, startKeptOwn } from './lib/kept';
    import { reserveTop } from './lib/ribbon';
    import { formatDateTime } from './common/functions';
    import { bytesToHex, derivePublicKey } from './lib/crypto';
    import { runTour } from './edet/tour';

    import MyWallet from './edet/wallet/MyWallet.svelte';
    import Requests from './edet/requests/Requests.svelte';
    import Transactions from './edet/transactions/Transactions.svelte';
    import MyContracts from './edet/contracts/MyContracts.svelte';
    import Receivables from './edet/contracts/Receivables.svelte';
    import Community from './edet/community/Community.svelte';
    import Support from './edet/support/Support.svelte';
    import Governance from './edet/governance/Governance.svelte';
    import Settings from './edet/Settings.svelte';
    import Network from './edet/network/Network.svelte';
    import Help from './edet/help/Help.svelte';
    import NodeScreen from './edet/node/NodeScreen.svelte';
    import Onboarding from './edet/onboarding/Onboarding.svelte';
    import UnlockVault from './edet/UnlockVault.svelte';
    import { custodyUnavailable, custodyUnreadable, isLocked, lock, lockState, passphraseUnverified, resetUnreadableVault, withTimeout } from './common/vault';
    import { READ_TIMEOUT_MS } from './lib/vouch';
    import BootFailure from './components/BootFailure.svelte';

    /**
     * Where the drawer stops overlaying the page and starts sitting beside it.
     *
     * Material's expanded breakpoint, and the stylesheet's `@media` uses the
     * same number. Below it the drawer is out of flow over the content and a
     * section closes it; at or above it the drawer takes its own column and
     * only the menu button opens or closes it — there is room for both, so
     * nothing should move under the member while they navigate.
     */
    const DRAWER_BREAKPOINT = 840;

    /**
     * **MDC caches a slider's track rectangle, and nothing was telling it to
     * look again.** SMUI's `Slider` asks the Svelte context for
     * `SMUI:addLayoutListener` and registers its own `layout` there; the
     * containers that provide it are `Dialog` and `List`, so a slider sitting
     * in an ordinary page had nobody to hear it. After a rotation the thumb
     * therefore sat at the position the OLD width put it, ahead of the value
     * bar that had already been redrawn — visible on the acceptance rule's two
     * sliders and the support circle's row of them.
     *
     * Provided here, at the root, because the width of a page changes for two
     * different reasons and both belong to this component: the screen turns,
     * and the drawer takes or gives back its column. Every SMUI component
     * beneath this one now gets told about both.
     */
    const layoutListeners: Array<() => void> = [];
    setContext('SMUI:addLayoutListener', (listener: () => void) => {
        layoutListeners.push(listener);
        return () => {
            const i = layoutListeners.indexOf(listener);
            if (i >= 0) layoutListeners.splice(i, 1);
        };
    });

    function relayout(): void {
        // A frame later: `resize` fires before the new geometry has settled,
        // and a rect read now is the one being replaced.
        requestAnimationFrame(() => {
            for (const listener of [...layoutListeners]) {
                try {
                    listener();
                } catch {
                    // A component torn down between the event and this frame.
                }
            }
        });
    }

    /**
     * Whether the drawer is covering the page, asked of the SAME media query
     * the stylesheet uses, so the two cannot disagree. A `resize` listener
     * reading `innerWidth` fires before a rotation has settled and can keep
     * the old width: the drawer was then an overlay in the CSS and docked for
     * the script, and a section neither closed it nor showed the scrim. The
     * query's `change` event fires after layout.
     */
    const narrowQuery =
        typeof window !== 'undefined' && typeof window.matchMedia === 'function'
            ? window.matchMedia(`(max-width: ${DRAWER_BREAKPOINT - 1}px)`)
            : null;
    let narrowNav = narrowQuery?.matches ?? false;
    const onNarrowChange = () => {
        narrowNav = narrowQuery?.matches ?? false;
    };
    narrowQuery?.addEventListener('change', onNarrowChange);

    // Open where there is room for it, shut where there is not. Read once, at
    // the width the app started in: after that it is the member's, and a
    // rotation must not reopen a drawer they closed.
    let openDrawer = !narrowNav && typeof window !== 'undefined';
    let openSection = 0;
    let topAppBar: TopAppBar;

    /**
     * **What the drawer is told, kept apart from what the member asked.**
     * MDC's foundation ignores a close that arrives while the drawer is still
     * animating open (and the reverse), and the prop it is handed only acts
     * when it CHANGES, so a section tapped just after the menu left the
     * drawer open with the app believing it shut: no scrim, a tap that did
     * nothing, and the menu button one press behind. After the animation
     * has had its time, what MDC did is read off its class and, where it
     * differs from what was asked, the prop is stepped through the value
     * MDC holds and back so the request is made again.
     */
    let drawerProp = openDrawer;
    $: drawerProp = openDrawer;
    let settleToken = 0;
    const DRAWER_SETTLE_MS = 400;

    async function settleDrawer(want: boolean): Promise<void> {
        const token = ++settleToken;
        await new Promise((r) => setTimeout(r, DRAWER_SETTLE_MS));
        if (token !== settleToken || want !== openDrawer) return;
        const el = document.getElementById('app-drawer');
        if (!el) return;
        // A transition that never reports its end leaves MDC in "animating",
        // where it ignores every request: end it.
        if (/\bmdc-drawer--(animate|opening|closing)\b/.test(el.className)) {
            el.dispatchEvent(new Event('transitionend', { bubbles: true }));
            await tick();
        }
        const isOpen = el.classList.contains('mdc-drawer--open');
        if (isOpen !== want) {
            drawerProp = isOpen;
            await tick();
            if (token === settleToken) drawerProp = want;
        }
    }
    $: if (typeof document !== 'undefined') void settleDrawer(openDrawer);

    /**
     * The number a drawer item carries, or 0: Requests counts signatures owed
     * BY you. Nothing else on the ledger waits on a member's decision without
     * an entry there — a support listing asks nothing of whoever it names.
     */
    $: drawerCount = (section: number): number => (section === 11 ? $pendingCount : 0);
    // The identity vault must decrypt before anything can render or sign.
    let booted = false;
    let bootFailed = false;
    // Render order, and which sections are listed at all, from `lib/nav.ts`:
    // Governance for the members who act in it, and a read-only section of
    // Community for everybody else; Network and Help for every member. Ids
    // are stable (11 = Requests, listed after Transactions without renumbering
    // the others; 12 = Network and 13 = Help, listed around Settings; 14 =
    // Node, after Network, where a node is set up on this computer). 6 and 9
    // are retired: the gaps are deliberate, because these ids key the locale
    // strings and the tour, and renumbering would silently re-label every
    // screen below them in six languages.
    $: sections = drawerSections(roleOf($myMember, $networkView?.dust ?? 0.01), $nodeHere);
    // The node removed under Settings while its section was open: the page
    // it was is gone, and Settings, where it was removed, is what is open.
    $: if (openSection === SECTION.node && !$nodeHere) openSection = SECTION.settings;
    const SECTION_ICONS: Record<number, string> = {
        0: 'account_balance_wallet',
        1: 'swap_horiz',
        11: 'draw',
        2: 'description',
        3: 'request_quote',
        4: 'groups',
        5: 'diversity_3',
        7: 'savings',
        8: 'how_to_vote',
        10: 'settings',
        12: 'lan',
        13: 'menu_book',
        14: 'dns',
    };
    const SECTION_TOUR: Record<number, string | undefined> = {
        0: 'drawer-wallet',
        1: 'drawer-transactions',
        2: 'drawer-contracts',
        3: 'drawer-receivables',
        4: 'drawer-community',
        5: 'drawer-support',
        10: 'drawer-settings',
        12: 'drawer-network',
        13: 'drawer-help',
    };

    $: if ($localizationSettings.locale) {
        $locale = $localizationSettings.locale;
        // Keep <html lang> in sync so screen readers announce content in the
        // correct language.
        if (typeof document !== 'undefined') {
            document.documentElement.lang = $localizationSettings.locale.split('-')[0];
        }
    }

    // Shepherd tour host. `runTour` calls these two hooks before each step to
    // open the drawer and switch to the target section — otherwise the
    // popovers would anchor to invisible elements. The same host powers the
    // first-run flow and Help's "Replay tour".
    const tourHost = {
        setDrawerOpen: (o: boolean) => { openDrawer = o; },
        setSection:    (idx: number) => { openSection = idx; },
        hasWallet:     () => get(currentActorId) !== null || get(pendingIdentity) !== null,
    };
    let tourRunning = false;

    async function startTour(): Promise<void> {
        if (tourRunning) return;
        tourRunning = true;
        try {
            await runTour(tourHost);
        } finally {
            tourRunning = false;
            markTourSeen();
            lsSet('edet-tour-seen', '1');
            if ($onboardingIsReplay) {
                // Help's "Replay tour" — onboarding already completed
                // once, so `advance()`'s wizard sequencing would misfire.
                // Just return to the app.
                completeOnboarding();
            } else {
                // Advance rather than complete outright: this re-shows the
                // <Onboarding /> overlay on the `economics-intro` step. That
                // step's own "Continue" calls completeOnboarding().
                advance();
            }
        }
    }

    // When the onboarding store lands on `tour`, unmount the overlay (see
    // gate on <Onboarding /> below) and launch Shepherd against the real app
    // DOM. Guard on `$firstLoadDone` so the tour never starts before the
    // node has answered once — the wallet metrics it points at would be
    // empty placeholders.
    $: if ($onboardingStep === 'tour' && !tourRunning && $firstLoadDone) {
        void startTour();
    }

    /**
     * Stale-profile self-heal: an identity restored on this device may no
     * longer match the ledger (a dev cluster that re-ran genesis, or a key
     * rotated away elsewhere). If the held key does not resolve to the
     * stored member id, drop the acting identity and let onboarding run —
     * never destroy the secret. Unreachable node → keep the identity, and
     * **ask again** (`ACTOR_RECHECK_MS`) until an answer decides it: a boot
     * while nothing could be confirmed kept a stale id for the whole session,
     * and on a chain founded again that id was a stranger's, whose debts the
     * wallet showed as the member's own (walk 3 on the handset, 2026-10-07).
     */
    const ACTOR_RECHECK_MS = 30_000;
    /**
     * **The longest the first screen waits on that check.** Each read in it
     * is bounded (`READ_TIMEOUT_MS`), but there are up to ten of them, and a
     * node that takes the connection and never answers held the boot on a
     * bare spinner, with no shell and no ribbon, for as long as it was
     * silent. Past this the app opens on the identity it holds, as it does
     * when no node answers at all, and the check carries on behind it: it
     * clears the identity if the validators say the key is not its, and asks
     * again while nothing decides it.
     */
    const BOOT_CHECK_MS = 3_000;
    let actorRecheck: ReturnType<typeof setTimeout> | null = null;
    async function validateActor(): Promise<void> {
        if (actorRecheck !== null) {
            clearTimeout(actorRecheck);
            actorRecheck = null;
        }
        const id = get(currentActorId);
        if (id === null) return;
        const decided = await checkActorOnce(id);
        if (!decided && get(currentActorId) === id) {
            actorRecheck = setTimeout(() => void validateActor(), ACTOR_RECHECK_MS);
        }
    }

    /** One pass of the check: true once an answer decided it (the key holds
     *  the member, or the validators signed that it does not), false while
     *  nothing could decide. */
    async function checkActorOnce(id: number): Promise<boolean> {
        const secret = heldSecret(id);
        if (!secret) {
            clearActor();
            return true;
        }
        const keyHex = bytesToHex(derivePublicKey(secret));
        for (let attempt = 0; attempt < 10; attempt++) {
            try {
                // Runs right after vault unlock, before the actor is
                // confirmed — so it carries a proof over this very key rather
                // than the acting member's id. It holds the secret for this
                // key, so proving it costs nothing.
                // The proof binds the DECLARED chain, and before the first
                // poll nothing has confirmed this node serves it: ask once.
                // No confirmed chain is "cannot check", which keeps the
                // identity like an unreachable node does.
                const proof =
                    keyProof(derivePublicKey(secret), secret, 'GET', `/whois/${keyHex}`, undefined, get(activeBase)) ??
                    ((await primeViewerChain())
                        ? keyProof(derivePublicKey(secret), secret, 'GET', `/whois/${keyHex}`, undefined, get(activeBase))
                        : undefined);
                if (!proof) return false;
                const who = await api.whois(get(activeBase), keyHex, proof, READ_TIMEOUT_MS);
                // A refusal is not an answer about this key.
                if (who.error !== undefined) return false;
                if (who.member === id) return true;
                // **Dropped only on what the validators signed**
                // (`node.ts::actorHolds`): the reading node's word is
                // anybody's on a plain-HTTP path, and a forged answer here
                // sends a member back to onboarding for a key they hold.
                const holds = await actorHolds(derivePublicKey(secret), secret, id, who.member ?? null);
                if (holds === 'not') clearActor();
                return holds !== 'unknown';
            } catch {
                await new Promise((r) => setTimeout(r, 500));
            }
        }
        return false;
    }

    // A tap the Android shell dropped under another app's window is said,
    // from the first screen on (`lib/obscured.ts`).
    const stopObscuredNotice = startObscuredNotice();

    onMount(async () => {
        // **Before anything renders a control.** The room the system bars take
        // is a layout fact, not a wallet fact: it must not wait on the vault,
        // or the unlock screen and the first frame of every page are drawn
        // under the navigation bar and only straighten out later.
        void applySystemInsets();
        // The window starts refusing screenshots and stays so until the page
        // says the screen is an ordinary one (`lib/secureWindow.ts`).
        void syncSecureWindow();
        // The passphrase gate comes FIRST, because the vault cannot be opened
        // without it: `loadVault` throws `vault-locked` rather than returning
        // an empty ring, so asking afterwards would present a boot failure to
        // a member whose only problem is that they have not typed it yet.
        if (await isLocked()) {
            lock();
            return;
        }
        await boot();
    });

    /**
     * A vault that shut while the app ran (`lib/relock.ts`) is only reopened:
     * everything `boot` started is still running, and the ring is what it
     * needs back.
     */
    async function reopen(): Promise<void> {
        try {
            await initActors();
        } catch (e) {
            console.error('vault reopen failed', e);
            bootFailed = true;
        }
    }

    /** Everything that needs the vault open. Entered after the first unlock. */
    async function boot(): Promise<void> {
        // Open the encrypted identity vault before anything renders: every
        // write path signs with secrets that live in it.
        try {
            await initActors();
        } catch (e) {
            console.error('vault init failed', e);
            bootFailed = true;
            return;
        }
        await withTimeout(validateActor(), BOOT_CHECK_MS, 'the identity check').catch(() => undefined);
        booted = true;
        // What the ledger said last is kept, and read while no node answers
        // (`lib/offline.ts`), and so are the acting identity's own figures
        // and history (`lib/kept.ts`).
        startLastRead();
        startKeptOwn();
        startPolling();
        // The codes this device showed are asked after every poll whether
        // the seller completed them (`settleOpenOffers` asks the nodes every
        // ten seconds at most), and retired once the ledger has decided; and
        // what was signed while no node answered is sent (`sendWaiting`); and
        // the acting member's pass is read again when it is due
        // (`lib/pass.ts::refreshPass`), so a purchase made with no node
        // answering has one to show.
        const nameOf = (p: api.Party) => (api.partyMember(p) !== null ? get(memberName)(api.partyMember(p)!) : `${(api.partyKeyHex(p) ?? '').slice(0, 8)}…`);
        networkView.subscribe((v) => {
            if (v) void settleOpenOffers(nameOf);
            if (v) void sendWaiting(nameOf);
            if (v) void refreshPass();
        });
        // A reading node caught showing figures the validators did not sign,
        // round after round (`lib/confirm.ts`), is read from no more, and the
        // member is told which one.
        onContradiction((url, path) => {
            if (!distrust(url, path)) return;
            errorStore.pushError(
                get(_)('network.distrusted', {
                    values: { url },
                    default: `Stopped reading from ${url}: it showed figures the validators did not sign. This app now reads from another node of your network.`,
                }),
                'warning',
            );
        });
        // A node that answers a signed read in a form no honest node sends —
        // an envelope this device cannot open, or one in the clear
        // (`api/transport.ts::answerBody`) — takes a strike each time, and after
        // `STRIKES` of them is read from no more, the same way. **Only where
        // a key of the known set attested that answer**: otherwise it is
        // anybody's on the path, a transport fault, and the node is only
        // sidelined for the session (`node.ts::sideline`), never struck.
        api.onSealedFault((url, path, fault, attested) => {
            console.warn(`[sealed] ${url}${path}: ${fault}${attested ? '' : ' (unattested: sidelined, not struck)'}`);
            if (answerFault(url, path, attested) !== 'distrusted') return;
            // Said for what was seen: an answer in the clear to a read that
            // carried the member's signature is a downgrade, not something
            // this device "could not open".
            errorStore.pushError(
                fault === 'unsealed'
                    ? get(_)('network.unsealedAnswer', {
                          values: { url },
                          default: `Stopped reading from ${url}: it answered a read that carried your signature in the clear, which an honest node never does. This app now reads from another node of your network.`,
                      })
                    : get(_)('network.unopenable', {
                          values: { url },
                          default: `Stopped reading from ${url}: it sent answers this device could not open, which an honest node never does. This app now reads from another node of your network.`,
                      }),
                'warning',
            );
        });
        // The wallet's acceptance rule, applied to the pending pool for as
        // long as this app is running and the vault unlocked.
        startAcceptance();
        // And what keeps it running once the member looks elsewhere: a tray on
        // the desktop, a foreground service and a re-resumed WebView on
        // Android. After `startPolling`, because its visibility handler only
        // ever re-paces a poll that has already started.
        startBackground();
        // And whether this computer runs a node the app watches (desktop
        // Linux, once one is set up under Settings): the Node section.
        void loadNodeHost();
        // And what shuts a vault left open with the rule off: a passphrase
        // asked again once the page has been away for a while.
        startRelock();
        // And the half the rule cannot decide: a request left in the hold
        // band, or one out of its lane.
        startWaitingNotices();
        // A debt of this member's falling due or past due, said once per
        // contract per state.
        startDueNotices();
        // And a proposal the live roll carries only because seed members are
        // silent: said to a seed member once per proposal, with the day it
        // takes effect unless one of them signs.
        startSilenceNotices();

        // First-run wizard gate: any outstanding step launches the wizard at
        // the earliest one.
        // First run: options, then what edet is, then a NETWORK, then a key,
        // then the tour. The network comes before the key because a key earns
        // standing on one ledger and cannot carry it to another.
        // A key is "held" whether or not the ledger has a row for it yet —
        // making one is local, and the trade that seats it is waited for in
        // the wallet, not here.
        const needsLocaleSetup = !hasUserConfiguredLocale();
        // Asked before the key, because standing cannot be carried between
        // ledgers — see `NetworkChoiceStep`. A launcher-pinned instance
        // (`EDET_NODE`) has no choice to make.
        // A flag of its own, NOT `lsGet('edet-network') === null`: `node.ts`'s
        // `networkId` store persists on subscription, so its default is
        // already in storage before this line runs and the step would never
        // appear on a genuine first run. Mirrors `edet-economics-seen`.
        const needsNetwork = !nodeUrlLocked && lsGet('edet-network-chosen') !== '1';
        const needsEconomics = lsGet('edet-economics-seen') !== '1';
        const needsKey = $currentActorId === null && get(pendingIdentity) === null;
        const needsTour = lsGet('edet-tour-seen') !== '1';
        if (needsLocaleSetup || needsNetwork || needsEconomics || needsKey || needsTour) {
            beginOnboarding({ needsLocaleSetup, needsNetwork, needsEconomics, needsKey, needsTour });
        } else {
            completeOnboarding();
        }
    }

    /**
     * The two ways out of a vault this device cannot open, and both are the
     * member's to take. Trying again costs nothing and is the right answer to
     * a fault that has cleared. Starting over destroys the sealed vault and
     * the key blob that protected it, so it asks twice: once to show what it
     * does, once to do it (`BootFailure.svelte`).
     */
    let resetting = false;

    async function retryBoot(): Promise<void> {
        bootFailed = false;
        custodyUnreadable.set(false);
        custodyUnavailable.set(false);
        // A passphrase taken while the device key was not there to check it
        // (`vault.ts::unlock`) is asked again, now that the key may be back:
        // retried unchecked, a wrong one would read as a vault that will not open.
        if (passphraseUnverified()) {
            lock();
            return;
        }
        await boot();
    }

    async function startOverFromPhrase(): Promise<void> {
        resetting = true;
        try {
            await resetUnreadableVault();
            requestRestore();
            bootFailed = false;
            await boot();
        } finally {
            resetting = false;
        }
    }

    onDestroy(() => {
        narrowQuery?.removeEventListener('change', onNarrowChange);
        stopPolling();
        stopAcceptance();
        stopBackground();
        stopObscuredNotice();
        stopWaitingNotices();
        stopDueNotices();
        stopSilenceNotices();
    });

    function toggleDrawer() {
        openDrawer = !openDrawer;
        // Taking or giving back the drawer's column resizes every page under
        // it, and no `resize` event says so.
        relayout();
    }

    function toggleSection(section: number) {
        openSection = section;
        // Only where it is covering what the member just chose. Asked again
        // here, at the tap, so a stale flag cannot leave it open.
        if (narrowQuery?.matches ?? narrowNav) openDrawer = false;
    }

    // A page that points at another section asks for it here (`sectionRequest`).
    $: if ($sectionRequest !== null) {
        toggleSection($sectionRequest);
        sectionRequest.set(null);
    }

    // Automatically reset scroll positions whenever the active section changes
    $: {
        if (openSection !== undefined && typeof document !== 'undefined') {
            const resetScroll = () => {
                const containers = document.querySelectorAll('.mdc-top-app-bar--fixed-adjust');
                containers.forEach(el => {
                    el.scrollTop = 0;
                });

                const mainContent = document.getElementById('main-content');
                if (mainContent) mainContent.scrollTop = 0;

                const content = document.getElementById('content');
                if (content) content.scrollTop = 0;

                window.scrollTo(0, 0);
            };

            resetScroll();

            // Run again after layout updates to handle async component mounts
            tick().then(() => {
                resetScroll();
                setTimeout(resetScroll, 0);
                setTimeout(resetScroll, 50);
                setTimeout(resetScroll, 150);
            });
        }
    }
</script>

<svelte:window on:resize={relayout} on:orientationchange={relayout} />

<ErrorSnackBar />

<!-- Skip-to-content link: only visible on keyboard focus. -->
<a href="#main-content" class="skip-to-content">{$_('app.skipToContent', {default: 'Skip to content'})}</a>

<!-- **Not before a network is chosen**: with none, the read has no node to ask
     and reports it unreachable, which says the wrong thing to somebody who has
     not been asked yet. **Offline is said here and only here** (`lib/offline.ts`),
     with the time the figures on screen were read: the one place a member
     learns that what they see is the ledger's last word, not its current one.
     **It covers nothing**: `reserveTop` publishes its height, and the frame,
     the full-page screens and the overlays start below it (`lib/ribbon.ts`). -->
{#if !$nodeUp && !($onboardingActive && !$onboardingState.networkChosen)}
    <div class="connection-banner" role="alert" aria-live="assertive" use:reserveTop>
        <i class="material-icons" aria-hidden="true">wifi_off</i>
        <span>
            {$readAsOf !== null
                ? $_('app.offlineAsOf', {
                      values: { time: formatDateTime($readAsOf) },
                      default: `Offline: no node is answering. What you see was read on ${formatDateTime($readAsOf)}. Retrying…`,
                  })
                : $_('app.offline', {
                      default: 'Offline: no node is answering. Retrying…',
                  })}
        </span>
    </div>
{/if}

<!-- Not while the vault is shut: a lock drops the ring, so a held identity
     with no account yet reads as nobody until the passphrase is entered. -->
{#if booted && !bootFailed && $lockState !== 'locked' && $currentActorId === null && $pendingIdentity === null && !$onboardingActive}
    <div class="browsing-banner">
        <i class="material-icons" aria-hidden="true">visibility</i>
        <span>{$_('app.browsing.note', { default: 'You are looking around. Trading needs an identity on this device.' })}</span>
        <button type="button" class="browsing-cta" on:click={() => resumeActorChoice()}>
            {$_('app.browsing.cta', { default: 'Set one up' })}
        </button>
    </div>
{/if}

{#if $lockState === 'locked'}
    <UnlockVault onUnlocked={booted ? reopen : boot} />
{:else if bootFailed}
    <BootFailure {resetting} onRetry={retryBoot} onStartOver={startOverFromPhrase} />
{:else if $isLoading || !booted}
    <div class="full-page-center">
        <CircularProgress class="circular-progress" indeterminate/>
    </div>
{:else}
    <div class="drawer-frame">
    <Drawer id="app-drawer" open={drawerProp} variant="dismissible" aria-label={$_('app.navigation', {default: 'Navigation'})}>
        <Header class="drawer-header">
            <div class="drawer-brand-container">
                <img src="/icon.svg" alt="edet logo" class="drawer-logo" />
                <div class="drawer-brand-text">
                    <Title class="drawer-title">{$_('app.name', { default: 'edet' })}</Title>
                    <!-- svelte-ignore missing-declaration -->
                    <Subtitle class="drawer-subtitle"><ProtocolStamp version={__APP_VERSION__} /></Subtitle>
                </div>
            </div>
        </Header>
        <Content>
            <List>
                {#each sections as section}
                    <Item onclick={() => toggleSection(section)}
                        activated={openSection === section}
                        data-tour={SECTION_TOUR[section]}>
                        <Graphic class="material-icons">{SECTION_ICONS[section]}</Graphic>
                        <span>
                            {$_('app.sections.' + section)}{drawerCount(section) > 0 ? ` · ${drawerCount(section)}` : ''}
                        </span>
                    </Item>
                {/each}
            </List>
        </Content>
    </Drawer>

    <!-- Only where the drawer covers the page: a scrim over content that is
         still there, so a tap anywhere outside the list dismisses it. A
         button, not a div, so it is reachable without a pointer. -->
    {#if openDrawer && narrowNav}
        <button
            type="button"
            class="drawer-scrim"
            aria-label={$_('app.closeNav', { default: 'Close navigation' })}
            on:click={() => (openDrawer = false)}
        ></button>
    {/if}

    <AppContent class="app-content">
        <TopAppBar bind:this={topAppBar} variant="fixed">
            <Row>
                <Section>
                    <IconButton
                        class="material-icons"
                        aria-label={$_('app.toggleNav', {default: 'Toggle navigation'})}
                        aria-expanded={openDrawer}
                        aria-controls="app-drawer"
                        onclick={() => toggleDrawer()}>menu</IconButton>
                    <Title>{$_('app.sections.' + openSection)}</Title>
                </Section>
            </Row>
        </TopAppBar>
        <AutoAdjust {topAppBar}>
            <main id="main-content" tabindex="-1">
                <div id="content">
                    {#if openSection === 0}
                        <MyWallet></MyWallet>
                    {:else if openSection === 1}
                        <Transactions></Transactions>
                    {:else if openSection === 11}
                        <Requests></Requests>
                    {:else if openSection === 2}
                        <MyContracts></MyContracts>
                    {:else if openSection === 3}
                        <Receivables></Receivables>
                    {:else if openSection === 4}
                        <Community></Community>
                    {:else if openSection === 5}
                        <Support></Support>
                    {:else if openSection === 8}
                        <Governance></Governance>
                    {:else if openSection === 10}
                        <Settings></Settings>
                    {:else if openSection === 12}
                        <Network></Network>
                    {:else if openSection === 13}
                        <Help></Help>
                    {:else if openSection === 14}
                        <NodeScreen></NodeScreen>
                    {/if}
                </div>
            </main>
        </AutoAdjust>
    </AppContent>
    </div>

    {#if $onboardingActive && $onboardingStep !== 'tour'}
        <Onboarding />
    {/if}
{/if}


<style>
    /* Skip-to-content: visually hidden until focused by keyboard */
    .skip-to-content {
        position: absolute;
        left: -9999px;
        top: 8px;
        z-index: 10000;
        padding: 8px 16px;
        background: var(--mdc-theme-primary, #6200ee);
        color: #fff;
        border-radius: 4px;
        font-size: 0.9rem;
        font-weight: 600;
        text-decoration: none;
    }
    .skip-to-content:focus {
        left: 8px;
    }

    .browsing-banner {
        position: fixed;
        bottom: 0;
        left: 0;
        right: 0;
        z-index: 9000;
        display: flex;
        align-items: center;
        justify-content: center;
        gap: 8px;
        padding: 8px calc(12px + max(env(safe-area-inset-right, 0px), var(--edet-inset-right, 0px)))
            calc(8px + max(env(safe-area-inset-bottom, 0px), var(--edet-inset-bottom, 0px)))
            calc(12px + max(env(safe-area-inset-left, 0px), var(--edet-inset-left, 0px)));
        background: var(--mdc-theme-secondary, #018786);
        color: #fff;
        font-size: 0.85rem;
    }
    .browsing-banner .material-icons {
        font-size: 18px;
    }
    .browsing-cta {
        border: 1px solid rgba(255, 255, 255, 0.7);
        background: transparent;
        color: inherit;
        font: inherit;
        font-weight: 600;
        padding: 2px 10px;
        border-radius: 4px;
        cursor: pointer;
    }

    /* The two ribbons sit outside `.drawer-frame`, so they take the system
       bars' room themselves (the frame's comment says why `env()` alone is
       not enough), or they land under the camera and the on-screen buttons.
       The top one then gives its whole height back as `--edet-ribbon`
       (`lib/ribbon.ts`), which the frame takes as its top inset: the app bar
       and its menu button start where the ribbon ends, never under it. */
    .connection-banner {
        position: fixed;
        top: 0;
        left: 0;
        right: 0;
        z-index: 9000;
        display: flex;
        align-items: center;
        justify-content: center;
        gap: 8px;
        padding: calc(6px + max(env(safe-area-inset-top, 0px), var(--edet-inset-top, 0px)))
            calc(12px + max(env(safe-area-inset-right, 0px), var(--edet-inset-right, 0px))) 6px
            calc(12px + max(env(safe-area-inset-left, 0px), var(--edet-inset-left, 0px)));
        background: #d32f2f;
        color: #fff;
        font-size: 0.85rem;
    }

    main {
        padding: 0;
        margin: 0 auto;
        display: flex;
        flex-direction: column;
        width: 100%;
        max-width: 100vw;
        overflow-x: hidden;
        box-sizing: border-box;
        align-items: center;
        outline: none;
    }

    @media (min-width: 640px) {
        main {
            width: 100%;
            max-width: 1600px;
        }
    }

    /*
     * Sticky layout: fixed TopAppBar + sticky dismissible Drawer.
     *
     * SMUI's dismissible drawer renders:
     *   <aside class="mdc-drawer mdc-drawer--dismissible">   ← sibling
     *   <div   class="mdc-drawer-app-content app-content">   ← sibling
     *     <header class="mdc-top-app-bar">                   ← fixed bar
     *     <div class="mdc-top-app-bar--fixed-adjust">        ← scrollable area
     *
     * Strategy:
     *   - The drawer + app-content row gets height:100dvh / overflow:hidden
     *     so it never itself scrolls.
     *   - The drawer gets height:100% / overflow-y:auto so its nav list
     *     scrolls independently without affecting the rest.
     *   - The AutoAdjust div (fixed-adjust) is the only scrolling element.
     *   - The fixed TopAppBar is raised ABOVE the drawer, which it is not by
     *     default — see the z-index rule below.
     *
     * **`dvh`, not `vh`.** On a phone `100vh` is the viewport with the URL
     * bar and system insets ignored, so it is TALLER than what you can see:
     * the frame overflows, the page itself scrolls, and the drawer slides up
     * into the band the fixed bar occupies. `dvh` is the visible viewport, so
     * the frame ends where the screen does and nothing behind it scrolls at
     * all. `vh` stays as the first declaration for engines without `dvh`.
     */

    /*
     * **`env()` is not enough on Android, and it fails SILENTLY.** Measured in
     * the live WebView on a handset: `safe-area-inset-top` reads 37 px and
     * `safe-area-inset-bottom` reads 0, because Android maps the safe area
     * from the display cutout and never from the navigation bar — so an
     * edge-to-edge page puts its own footer under the nav buttons and the
     * stylesheet has no way to know. `MainActivity` publishes what
     * `WindowInsetsCompat` reports as `--edet-inset-*`, and every inset below
     * is the `max()` of the two: a platform where `env()` is right is not
     * double-counted, and one where it is silent is still correct.
     *
     * The top inset takes the offline ribbon's height as a third term: the
     * ribbon already pads the system inset, so it is the larger whenever it
     * is up, and the bar starts where the ribbon ends instead of behind it.
     *
     * `--edet-bar` is the top app bar's height plus the top inset, in one
     * place. It was four copies of the same `calc`, and the bar's height
     * appears in each of them.
     */
    .drawer-frame {
        --edet-inset-t: max(env(safe-area-inset-top, 0px), var(--edet-inset-top, 0px), var(--edet-ribbon, 0px));
        --edet-bar: calc(56px + var(--edet-inset-t));
        position: relative;
        display: flex;
        /* border-box, or the paddings below ADD to the height and push the
           bottom of the app back under the bar this is reserving room for. */
        box-sizing: border-box;
        height: 100vh;
        height: 100dvh;
        overflow: hidden;
        padding-left: max(env(safe-area-inset-left, 0px), var(--edet-inset-left, 0px));
        padding-right: max(env(safe-area-inset-right, 0px), var(--edet-inset-right, 0px));
        padding-bottom: max(env(safe-area-inset-bottom, 0px), var(--edet-inset-bottom, 0px));
    }
    @media (min-width: 600px) {
        .drawer-frame {
            --edet-bar: calc(64px + var(--edet-inset-t));
        }
    }

    /* Drawer: participate in flex flow, full height, own scroll.
     *
     * `100%` of the frame's CONTENT box, not `100dvh`: the frame reserves the
     * bottom inset as padding, and a child sized to the whole viewport would
     * spend it again. */
    :global(.mdc-drawer--dismissible) {
        position: relative !important;
        height: calc(100% - var(--edet-bar));
        overflow-y: auto;
        flex-shrink: 0;
        margin-top: var(--edet-bar);
    }

    /*
     * **Narrow: the drawer covers the page instead of squeezing it.** Taking
     * 256 px out of a 408 px screen leaves a column nothing reads well in —
     * the wallet's own address wrapped into five lines behind it. Out of flow,
     * over the content, with a scrim that dismisses it; the app bar stays
     * above both, so the same button that opened it closes it. Above the
     * breakpoint there is room for both and it steals space as before, and
     * nothing but that button opens or closes it.
     *
     * 840 px is Material's expanded breakpoint, and the JS asks the same
     * query (`DRAWER_BREAKPOINT`) to decide whether picking a section closes
     * the drawer.
     */
    @media (max-width: 839px) {
        :global(.mdc-drawer--dismissible) {
            position: absolute !important;
            top: 0;
            bottom: 0;
            left: 0;
            height: auto;
            z-index: 6;
            box-shadow: 0 8px 24px rgba(0, 0, 0, 0.28);
        }
    }

    .drawer-scrim {
        position: absolute;
        top: var(--edet-bar);
        right: 0;
        bottom: 0;
        left: 0;
        z-index: 5;
        margin: 0;
        padding: 0;
        border: none;
        background: rgba(0, 0, 0, 0.32);
        cursor: pointer;
    }

    /* Portrait: push TopAppBar below the status bar.
     *
     * The fixed bar is positioned against the drawer-app-content box, so
     * MDC's `width: 100%` (of the viewport) overflows to the right by the
     * drawer's width once the drawer opens — which would push the inbox
     * button off-screen. Let the left/right edges size it instead. */
    :global(.mdc-top-app-bar) {
        padding-top: var(--edet-inset-t);
        left: 0;
        right: 0;
        width: auto;
        /*
         * **Above the drawer, which is not where MDC puts it.** The shipped
         * values are `$mdc-drawer-z-index: 6` against the top app bar's `4`,
         * so a dismissible drawer — `position: relative`, its own stacking
         * context — paints OVER the fixed bar wherever the two boxes meet.
         * In portrait that is every scroll: the nav list slid across the
         * title. 7 clears the drawer and stays under the tour's overlay and
         * the two banners, which sit in the thousands.
         */
        z-index: 7;
    }

    /* When closed, hide it but keep it in flow so layout doesn't jump */
    :global(.mdc-drawer--dismissible:not(.mdc-drawer--open)) {
        display: none !important;
    }

    /* AppContent: remove the margin SMUI adds for the abs-positioned drawer */
    :global(.mdc-drawer-app-content) {
        margin-left: 0 !important;
        margin-right: 0 !important;
    }

    :global(.mdc-drawer-app-content.app-content) {
        flex: 1 1 0;
        min-width: 0;
        /* The frame's content box, which already has the bottom inset taken
           off it — see `.drawer-frame`. */
        height: 100%;
        overflow: hidden;
        display: flex;
        flex-direction: column;
    }

    :global(.mdc-drawer-app-content.app-content .mdc-top-app-bar--fixed-adjust) {
        flex: 1 1 0;
        min-height: 0;
        overflow-y: auto;
        padding-top: var(--edet-bar);
    }

    .drawer-brand-container {
        display: flex;
        align-items: center;
        gap: 12px;
        padding: 16px 16px 8px;
    }

    .drawer-logo {
        width: 40px;
        height: 40px;
    }

    .drawer-brand-text {
        display: flex;
        flex-direction: column;
        min-width: 0;
    }

    :global(.drawer-title) {
        margin: 0 !important;
        line-height: 1.2 !important;
    }

    :global(.drawer-subtitle) {
        margin: 0 !important;
        line-height: 1.2 !important;
    }

    /* MDC spaces the title and the subtitle with invisible strut
       pseudo-elements sized for a one-line drawer header; the brand block
       sets its own line heights, so the struts only push the stamp away from
       the name. */
    :global(.drawer-title::before),
    :global(.drawer-title::after),
    :global(.drawer-subtitle::before),
    :global(.drawer-subtitle::after) {
        display: none !important;
    }
</style>
