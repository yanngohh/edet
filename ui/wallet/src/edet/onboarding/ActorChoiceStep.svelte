<script context="module" lang="ts">
  /** How long the step waits on its first reading of the ledger before it says so. */
  export const CONNECT_TIMEOUT_MS = 10_000;
</script>

<script lang="ts">
  /**
   * Step 2 of onboarding: establish who this device acts as. Two paths, both
   * production-shaped:
   *
   *   create   Generate a 12-word recovery phrase (shown once, never
   *            stored) and derive the Ed25519 identity key. The public key
   *            is handed — out of band — to an existing member, who records
   *            a trade with it. This screen then shows that trade for review,
   *            takes this device's signature on it, and becomes the member
   *            the ledger seats.
   *   restore  Re-enter a recovery phrase: the key is re-derived and the
   *            ledger is asked which membership it belongs to. A key no
   *            member holds yet is the identity of a phone whose first trade
   *            has not landed; this one can wait for that trade too, once the
   *            member has checked it is the same key (`holdUnseated`).
   *
   * **There is no third path, and there is no admission.**
   * One offered to self-admit into an "open trial tier"; it was gated on a
   * params field the node has never served, so it was unreachable, and the
   * transition behind it is gone — creation was unbillable, so it had to be
   * bounded by a ledger-wide per-epoch counter, which is a censorship lever
   * rather than a quota. An account is seated by the first bonded trade that
   * names its key: nobody approves it, and the counterparty who chose to trade
   * carries the bond for the row, which is the same first risk §Recourse already
   * names.
   *
   * Dev-harness founders onboard the same way: the launcher prints their
   * recovery phrases and each window restores one — no in-app shortcut.
   */
  import { onDestroy } from 'svelte';
  import { _ } from 'svelte-i18n';
  import { get } from 'svelte/store';
  import Button, { Label } from '@smui/button';
  import Textfield from '@smui/textfield';
  import CircularProgress from '@smui/circular-progress';

  import { firstLoadDone, activeBase, confirmedSeat, refreshSoon } from '../../lib/node';
  import { chooseActor, rememberSecret, setPendingSecret } from '../../lib/actors';
  import { setNickname } from '../../lib/names';
  import { keyProof } from '../../lib/viewer';
  import { chainIdOrReport } from '../../lib/submit';
  import * as api from '../../lib/api';
  import {
    bytesToHex,
    derivePublicKey,
    generatePhrase,
    isValidPhrase,
    secretFromPhrase,
    zero,
  } from '../../lib/crypto';
  import { advance, consumeRestoreRequest, goToStep, leaveActorChoice, markKeyHeld } from '../../common/onboardingStore';
  import { secureScreen } from '../../lib/secureWindow';
  import { errorStore } from '../../common/errorStore';

  type Mode = 'menu' | 'create' | 'restore';
  type CreatePhase = 'words' | 'confirm';

  let mode: Mode = consumeRestoreRequest() ? 'restore' : 'menu';
  // --- create path -------------------------------------------------------
  let phrase = '';
  let createPhase: CreatePhase = 'words';
  let confirmIndex = 0;
  let confirmInput = '';
  let nickname = '';

  // --- restore path ------------------------------------------------------
  let restoreInput = '';
  let restoring = false;
  /**
   * A phrase whose key no member holds yet, held in memory until the member
   * says whether this phone waits for its first trade, and zeroed otherwise.
   */
  let unseated: { secret: Uint8Array; keyHex: string } | null = null;

  function forgetUnseated() {
    if (unseated) zero(unseated.secret);
    unseated = null;
  }

  /** **The phrase does not outlive the step**, whichever way it is left. */
  function leaveRestore() {
    forgetUnseated();
    restoreInput = '';
    mode = 'menu';
  }
  onDestroy(() => {
    forgetUnseated();
    restoreInput = '';
    void secureScreen('phrase', false);
  });

  /**
   * **A community that does not answer is said, not waited on for ever.** The
   * step needs a first reading of the ledger, and a node that does not answer
   * (a wrong address, a phone off the network) left it spinning with no way
   * back. Past `CONNECT_TIMEOUT_MS` the step names the node and offers the
   * network step again; the poll goes on, so a node that answers later still
   * opens the step.
   */
  let unanswered = false;
  const connectTimer = setTimeout(() => (unanswered = true), CONNECT_TIMEOUT_MS);
  onDestroy(() => clearTimeout(connectTimer));

  /**
   * **A recovery phrase is on screen while this step creates or restores
   * one**: shown here once, or typed in, so the window refuses screenshots
   * while it is (`lib/secureWindow.ts`). A new phrase is drawn only once the
   * window is secure (`enterCreate`).
   */
  $: void secureScreen('phrase', mode === 'create' || mode === 'restore');

  /**
   * **Wait here for the first trade of a key made elsewhere.** The key enters
   * the pending slot exactly as a key made on this phone does (`checkConfirm`),
   * and the wallet waits for the trade that seats it (`PendingKeyWallet`,
   * `node.ts::pollKeyed`): whichever of the two phones is open when it comes
   * signs it, and both adopt the seat.
   */
  function holdUnseated() {
    if (!unseated) return;
    setPendingSecret(unseated.secret);
    forgetUnseated();
    restoreInput = '';
    markKeyHeld();
    advance();
    refreshSoon();
  }

  async function enterCreate() {
    await secureScreen('phrase', true);
    phrase = generatePhrase();
    createPhase = 'words';
    confirmInput = '';
    mode = 'create';
  }

  function toConfirm() {
    confirmIndex = Math.floor(Math.random() * 12);
    confirmInput = '';
    createPhase = 'confirm';
  }

  function checkConfirm() {
    const words = phrase.split(' ');
    if (confirmInput.trim().toLowerCase() === words[confirmIndex]) {
      // Secret enters the vault's pending slot; the phrase leaves memory.
      const secret = secretFromPhrase(phrase);
      setPendingSecret(secret);
      phrase = '';
      zero(secret);
      // **The key exists, so this step is done.** Everything after it —
      // handing the key over, the trade coming back to be signed — needs
      // another member and happens in `PendingKeyWallet`, where the app is
      // usable while it is waited for. Keeping it here was the wall.
      markKeyHeld();
      advance();
      refreshSoon();
    } else {
      errorStore.pushError(
        $_('onboarding.identity.confirmError', { default: "That's not the right word — check your written phrase." }),
      );
    }
  }

  function finish(memberId: number) {
    if (nickname.trim()) setNickname(memberId, nickname);
    chooseActor(memberId);
    markKeyHeld();
    advance();
    refreshSoon();
  }

  /**
   * Back to the app without an identity.
   *
   * The way past identity setup for somebody who would rather see the app
   * first. Making a key is the ordinary path now and it finishes here — what
   * needs another member is the trade, and that is waited for in the wallet.
   */
  function lookAround() {
    leaveActorChoice();
  }

  /** Re-derive the key from the phrase and ask the ledger who it is. */
  async function restore() {
    if (!isValidPhrase(restoreInput)) {
      errorStore.pushError($_('onboarding.identity.restoreInvalid', { default: 'That is not a valid recovery phrase.' }));
      return;
    }
    restoring = true;
    try {
      const secret = secretFromPhrase(restoreInput);
      const pubkey = derivePublicKey(secret);
      const keyHex = bytesToHex(pubkey);
      // Proves possession of the very key being looked up, which is what
      // makes this a self-resolve rather than a scan of someone else's
      // identity — the only lookup the node allows without a member id. The
      // proof binds the chain the member DECLARED; with none, or a node
      // naming another, the key is not proven to it and the member is told
      // why rather than told nobody holds it.
      const proof = chainIdOrReport() === null ? undefined : keyProof(pubkey, secret, 'GET', `/whois/${keyHex}`, undefined, get(activeBase));
      if (!proof) {
        zero(secret);
        return;
      }
      const who = await api.whois(get(activeBase), keyHex, proof);
      if (who.member === null || who.member === undefined) {
        // Nobody holds it yet: a phone whose first trade has not landed, or a
        // phrase typed wrong. The member tells which (`holdUnseated`).
        forgetUnseated();
        unseated = { secret, keyHex };
        return;
      }
      // **Filed under the member the validators signed for**
      // (`node.ts::confirmedSeat`): on the reading node's word alone, a forged
      // answer files this phrase's key under somebody else's id.
      const seated = await confirmedSeat(pubkey, secret, who.member);
      if (seated === null) {
        zero(secret);
        errorStore.pushError(
          $_('onboarding.identity.restoreUnconfirmed', {
            default: 'The validators have not confirmed which member holds this key, so nothing was restored. Try again in a moment.',
          }),
        );
        return;
      }
      rememberSecret(seated, secret);
      zero(secret);
      restoreInput = '';
      finish(seated);
    } finally {
      restoring = false;
    }
  }
</script>

<div class="step">
  <h2 class="step-title">
    {$_('onboarding.actorChoice.title', { default: 'Who are you in this community?' })}
  </h2>

  {#if !$firstLoadDone && unanswered}
    <p class="step-body">
      {$_('onboarding.actorChoice.unanswered', {
        values: { node: $activeBase || '—' },
        default: `Nothing has answered from ${$activeBase || '—'} yet. edet keeps trying; if the address is wrong, or you meant another community, choose the network again.`,
      })}
    </p>
    <div class="center-container">
      <Button variant="outlined" onclick={() => goToStep('network-choice')}>
        <Label>{$_('onboarding.actorChoice.chooseNetwork', { default: 'Choose the network again' })}</Label>
      </Button>
    </div>
  {:else if !$firstLoadDone}
    <div class="center-container" style="min-height: 20vh;">
      <CircularProgress class="circular-progress" indeterminate />
      <p class="step-body">{$_('onboarding.actorChoice.connecting', { default: 'Connecting to your community…' })}</p>
    </div>
  {:else if mode === 'menu'}
    <p class="step-body">
      {$_('onboarding.actorChoice.body', {
        default:
          'edet is a community ledger: everyone holds their own key, and nobody is admitted by anybody. Create an identity and trade with a member — that trade is what puts you on the ledger — or restore an identity from its recovery phrase.',
      })}
    </p>
    <div class="path-list">
      <button type="button" class="path-card" on:click={enterCreate}>
        <i class="material-icons" aria-hidden="true">fiber_new</i>
        <span class="path-text">
          <span class="path-title">{$_('onboarding.identity.createTitle', { default: 'Create a new identity' })}</span>
          <span class="path-desc">
            {$_('onboarding.identity.createDesc', {
              default:
                'Generates a 12-word recovery phrase; your first trade with a member is what creates your account, and the simplest is a sale to one who can pay you.',
            })}
          </span>
        </span>
      </button>
      <button type="button" class="path-card" on:click={() => (mode = 'restore')}>
        <i class="material-icons" aria-hidden="true">restore</i>
        <span class="path-text">
          <span class="path-title">{$_('onboarding.identity.restoreTitle', { default: 'I have a recovery phrase' })}</span>
          <span class="path-desc">
            {$_('onboarding.identity.restoreDesc', {
              default: 'Re-derives your key and finds your account on the ledger.',
            })}
          </span>
        </span>
      </button>
    </div>
    <div class="button-stack">
      <Button variant="outlined" onclick={lookAround}>
        <Label>{$_('onboarding.actorChoice.lookAround', { default: 'Look around first' })}</Label>
      </Button>
    </div>
  {:else if mode === 'create'}
    {#if createPhase === 'words'}
      <p class="step-body">
        {$_('onboarding.identity.phraseBody', {
          default:
            'This is your recovery phrase. Write it down and keep it offline — it is shown only once and never stored. Whoever holds it holds this identity; without it, a lost device means a lost key.',
        })}
      </p>
      <ol class="phrase-grid">
        {#each phrase.split(' ') as word, i}
          <li class="phrase-word"><span class="phrase-n">{i + 1}</span>{word}</li>
        {/each}
      </ol>
      <div class="button-stack">
        <Button variant="outlined" onclick={() => { phrase = ''; mode = 'menu'; }}>
          <Label>{$_('common.back', { default: 'Back' })}</Label>
        </Button>
        <Button variant="outlined" onclick={enterCreate}>
          <Label>{$_('onboarding.identity.regenerate', { default: 'Generate a different phrase' })}</Label>
        </Button>
        <Button variant="raised" onclick={toConfirm}>
          <Label>{$_('onboarding.identity.wroteIt', { default: 'I wrote it down' })}</Label>
        </Button>
      </div>
    {:else if createPhase === 'confirm'}
      <p class="step-body">
        {$_('onboarding.identity.confirmBody', {
          values: { n: confirmIndex + 1 },
          default: `To make sure it is written down: what is word number ${confirmIndex + 1} of your phrase?`,
        })}
      </p>
      <Textfield
        label={$_('onboarding.identity.confirmLabel', { values: { n: confirmIndex + 1 }, default: `Word ${confirmIndex + 1}` })}
        bind:value={confirmInput}
        style="width: 100%;"
      />
      <div class="button-stack">
        <Button variant="raised" onclick={checkConfirm}>
          <Label>{$_('common.confirm', { default: 'Confirm' })}</Label>
        </Button>
        <Button variant="outlined" onclick={() => (createPhase = 'words')}>
          <Label>{$_('common.back', { default: 'Back' })}</Label>
        </Button>
      </div>
    {/if}
  {:else if mode === 'restore'}
    <p class="step-body">
      {$_('onboarding.identity.restoreBody', {
        default:
          'Enter your 12-word recovery phrase. The key is re-derived locally — the phrase never leaves this device — and the ledger is asked which account it belongs to.',
      })}
    </p>
    {#if unseated}
      <p class="step-body" role="status">
        {$_('onboarding.identity.restoreUnseated', {
          default:
            'No member on this ledger holds this key yet. If it was made on another phone and its first trade has not been recorded, this phone can wait for that trade too, and whichever of the two is open when it comes signs it. Check first that the other phone shows this same key: a phrase typed wrong makes a key nobody holds, and an account opened on it could not be restored from the phrase you wrote down.',
        })}
      </p>
      <p class="unseated-key">
        <span class="unseated-short">{unseated.keyHex.slice(0, 8)}…{unseated.keyHex.slice(-4)}</span>
        <code>{unseated.keyHex}</code>
      </p>
      <div class="button-stack">
        <Button variant="outlined" onclick={forgetUnseated}>
          <Label>{$_('common.back', { default: 'Back' })}</Label>
        </Button>
        <Button variant="raised" onclick={holdUnseated}>
          <Label>{$_('onboarding.identity.restoreUnseatedHold', { default: 'Wait for its first trade here' })}</Label>
        </Button>
      </div>
    {:else}
      <!-- A recovery phrase is the identity: no keyboard learns it, corrects
           it or capitalises it. -->
      <Textfield
        textarea
        label={$_('onboarding.identity.restoreLabel', { default: 'Recovery phrase (12 words)' })}
        bind:value={restoreInput}
        input$autocomplete="off"
        input$spellcheck="false"
        input$autocapitalize="off"
        input$autocorrect="off"
        style="width: 100%;"
      />
      <Textfield
        label={$_('onboarding.actorChoice.nickname', { default: 'Display name on this device (optional)' })}
        bind:value={nickname}
        style="width: 100%;"
      />
      <div class="button-stack">
        <Button variant="outlined" onclick={leaveRestore}>
          <Label>{$_('common.back', { default: 'Back' })}</Label>
        </Button>
        <Button variant="raised" disabled={restoring} onclick={restore}>
          <Label>{$_('onboarding.identity.restore', { default: 'Restore' })}</Label>
        </Button>
      </div>
    {/if}
  {/if}
</div>

<style>
  .unseated-key {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin: 0;
  }
  .unseated-short {
    font-weight: 600;
  }
  .unseated-key code {
    font-size: 0.8rem;
    word-break: break-all;
  }
  .step {
    display: flex;
    flex-direction: column;
    gap: 18px;
    max-width: 640px;
    margin: 0 auto;
  }
  .step-title {
    margin: 0;
    color: var(--mdc-theme-primary);
  }
  .step-body {
    margin: 0;
    color: var(--mdc-theme-text-secondary-on-surface);
    line-height: 1.5;
  }
  .path-list {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .path-card {
    display: flex;
    align-items: flex-start;
    gap: 14px;
    padding: 16px;
    border-radius: 10px;
    border: 2px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
    background: var(--mdc-theme-surface, #fff);
    cursor: pointer;
    font: inherit;
    text-align: left;
    color: var(--mdc-theme-on-surface);
  }
  .path-card:hover {
    border-color: var(--mdc-theme-primary);
  }
  .path-card i {
    color: var(--mdc-theme-primary);
    font-size: 26px;
  }
  :global(.dark-theme) .path-card {
    background: #1e1e1e;
    border-color: rgba(255, 255, 255, 0.15);
  }
  .path-text {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .path-title {
    font-weight: 600;
  }
  .path-desc {
    font-size: 0.88rem;
    color: var(--mdc-theme-text-secondary-on-surface);
    line-height: 1.4;
  }
  .phrase-grid {
    list-style: none;
    margin: 0;
    padding: 16px;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(140px, 1fr));
    gap: 8px;
    border: 1px dashed var(--mdc-theme-text-hint-on-background, #ccc);
    border-radius: 10px;
    background: var(--mdc-theme-background, #fafafa);
  }
  :global(.dark-theme) .phrase-grid {
    background: rgba(255, 255, 255, 0.04);
    border-color: rgba(255, 255, 255, 0.15);
  }
  .phrase-word {
    font-family: monospace;
    font-size: 0.95rem;
    padding: 6px 10px;
    border-radius: 6px;
    background: var(--mdc-theme-surface, #fff);
    border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.08));
  }
  :global(.dark-theme) .phrase-word {
    background: #1e1e1e;
    border-color: rgba(255, 255, 255, 0.1);
  }
  .phrase-n {
    color: var(--mdc-theme-text-secondary-on-surface, #999);
    margin-right: 8px;
    font-size: 0.8rem;
  }
</style>
