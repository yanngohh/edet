<script lang="ts">
    /**
     * Camera QR scanner overlay. The camera is opened with `getUserMedia` into
     * a `<video>` and read about ten times a second, by the platform's
     * `BarcodeDetector` where it reads QR codes and otherwise by `lib/qr-decode`
     * on a frame drawn to a canvas. That decoder is dynamically imported, so it
     * (and the WebAssembly engine it starts) only loads when a scan is requested
     * on a platform with no detector of its own. Emits `scanned` with the
     * decoded text, `close` on dismiss. Falls back gracefully where no camera is
     * available — manual entry always remains.
     *
     * **The camera is released by whatever ends the scan**: a code read, the
     * member closing it, the component going away, a failure, and a camera that
     * only opens after the component is gone. `release` is the one place that
     * stops the tracks, and the camera lives exactly as long as the `<video>`
     * it fills (`attach`).
     */
    import { _ } from 'svelte-i18n';
    import { createEventDispatcher } from 'svelte';
    import Button, { Label } from '@smui/button';

    const dispatch = createEventDispatcher<{ scanned: string; close: void }>();

    /** What the frame is for; the default names an address, the common case. */
    export let title = '';

    /** How often a frame is read, at most: a decode never starts before the last one ended. */
    const FRAME_MS = 100;
    /** `HTMLMediaElement.HAVE_CURRENT_DATA`: the video holds a frame to read. */
    const HAVE_CURRENT_DATA = 2;

    /** The part of the platform's `BarcodeDetector` this reads; `lib.dom` does not type it. */
    interface NativeDetector {
        detect(source: HTMLVideoElement): Promise<Array<{ rawValue: string }>>;
    }
    interface NativeDetectorClass {
        new (init: { formats: string[] }): NativeDetector;
        getSupportedFormats(): Promise<string[]>;
    }

    let error = '';
    let video: HTMLVideoElement | null = null;
    let stream: MediaStream | null = null;
    let timer: ReturnType<typeof setTimeout> | null = null;
    /** Set once the scan is over, whichever way: nothing more is read, started or dispatched. */
    let released = false;

    let native: NativeDetector | null = null;
    let decoder: typeof import('../lib/qr-decode') | null = null;
    let canvas: HTMLCanvasElement | null = null;

    function stopTracks(media: MediaStream | null) {
        media?.getTracks().forEach((track) => track.stop());
    }

    function release() {
        released = true;
        if (timer !== null) clearTimeout(timer);
        timer = null;
        stopTracks(stream);
        stream = null;
        if (video) video.srcObject = null;
    }

    function finish(text: string) {
        if (released) return;
        release();
        dispatch('scanned', text);
    }

    function fail(e: unknown) {
        if (released) return;
        release();
        error = e instanceof Error ? e.message : String(e);
    }

    function cancel() {
        release();
        dispatch('close');
    }

    /**
     * The platform's own detector where there is one — Android's WebView has
     * `BarcodeDetector` and it is markedly more tolerant of blur and angle than
     * the bundled reader. It is used only where it says it reads QR codes.
     */
    async function platformDetector(): Promise<NativeDetector | null> {
        const Detector = (globalThis as { BarcodeDetector?: NativeDetectorClass }).BarcodeDetector;
        if (!Detector) return null;
        try {
            if (!(await Detector.getSupportedFormats()).includes('qr_code')) return null;
            return new Detector({ formats: ['qr_code'] });
        } catch {
            return null;
        }
    }

    /** One frame through `lib/qr-decode`: drawn whole at the stream's own size and read whole. */
    async function readWithZxing(source: HTMLVideoElement): Promise<string | null> {
        decoder ??= await import('../lib/qr-decode');
        const { videoWidth: width, videoHeight: height } = source;
        if (width === 0 || height === 0) return null;
        canvas ??= document.createElement('canvas');
        if (canvas.width !== width) canvas.width = width;
        if (canvas.height !== height) canvas.height = height;
        const context = canvas.getContext('2d', { willReadFrequently: true });
        if (!context) throw new Error('no canvas to read a frame with');
        context.drawImage(source, 0, 0, width, height);
        return await decoder.decode(context.getImageData(0, 0, width, height));
    }

    /** The text of the QR code in the frame on show, or `null` where there is none. */
    async function readFrame(source: HTMLVideoElement): Promise<string | null> {
        if (source.readyState < HAVE_CURRENT_DATA) return null;
        if (native) {
            try {
                return (await native.detect(source)).find((code) => code.rawValue !== '')?.rawValue ?? null;
            } catch {
                // A detector can exist with no service behind it (a WebView
                // whose barcode module is not installed): the rest of this
                // scan reads with the bundled one. (A read that fails because
                // the scan was just closed is no evidence of that.)
                if (released) return null;
                native = null;
            }
        }
        return readWithZxing(source);
    }

    async function tick(source: HTMLVideoElement) {
        timer = null;
        if (released) return;
        const began = performance.now();
        try {
            const text = await readFrame(source);
            if (released) return;
            if (text !== null) {
                finish(text);
                return;
            }
        } catch (e) {
            fail(e);
            return;
        }
        timer = setTimeout(() => void tick(source), Math.max(0, FRAME_MS - (performance.now() - began)));
    }

    async function start(source: HTMLVideoElement) {
        try {
            if (!navigator.mediaDevices?.getUserMedia) throw new Error('this device offers no camera to the app');
            const opened = await navigator.mediaDevices.getUserMedia({
                audio: false,
                video: {
                    facingMode: 'environment',
                    // Ask for a real sensor resolution. The default stream is
                    // whatever the browser picks, often 640x480, and the decode
                    // budget is pixels per QR module: a 61-module code across a
                    // 480-line frame has nothing left to lose. `ideal`, not
                    // `exact`, so a device that cannot do this still opens.
                    width: { ideal: 1920 },
                    height: { ideal: 1080 },
                },
            });
            // The member can close the scan while the camera is still opening:
            // what arrives then is switched off at once, never shown.
            if (released) {
                stopTracks(opened);
                return;
            }
            stream = opened;
            source.srcObject = opened;
            source.play().catch(fail);
            native = await platformDetector();
            if (released) return;
            void tick(source);
        } catch (e) {
            fail(e);
        }
    }

    /** Opens the camera into the `<video>` once it is on the page, and releases it when it leaves. */
    function attach(source: HTMLVideoElement) {
        video = source;
        void start(source);
        return { destroy: release };
    }
</script>

<div class="scan-overlay" role="dialog" aria-modal="true" aria-label={title || $_('scanner.title', { default: 'Scan a wallet address' })}>
    <div class="scan-shell">
        <h3 class="scan-title">{title || $_('scanner.title', { default: 'Scan a wallet address' })}</h3>
        <!--
            The WHOLE frame is read, not what the square shows: a crop would
            cap the pixels per module at what the crop holds, which no camera
            can get past. The square is only drawn over the picture, and the
            picture fills it (`cover`), so a code the camera sees beside the
            square reads too.
        -->
        <div class="scan-view">
            <video use:attach playsinline muted></video>
        </div>
        {#if error}
            <p class="scan-error">
                {$_('scanner.error', {
                    values: { message: error },
                    default: `Camera unavailable (${error}) — type or paste the address instead.`,
                })}
            </p>
        {/if}
        <div class="button-stack">
            <Button variant="outlined" onclick={cancel}>
                <Label>{$_('common.cancel', { default: 'Cancel' })}</Label>
            </Button>
        </div>
    </div>
</div>

<style>
    .scan-overlay {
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
    .scan-shell {
        background: var(--mdc-theme-surface, #fff);
        border-radius: 12px;
        padding: 16px;
        width: min(560px, 100%);
        display: flex;
        flex-direction: column;
        gap: 12px;
    }
    :global(.dark-theme) .scan-shell {
        background: #1e1e1e;
    }
    .scan-title {
        margin: 0;
        color: var(--mdc-theme-primary);
        font-size: 1.1rem;
    }
    /* A square as wide as the shell, and no taller than the screen has room
       for beside the title and the button. */
    .scan-view {
        position: relative;
        width: min(100%, 60vh);
        aspect-ratio: 1;
        margin: 0 auto;
        background: #000;
        border-radius: 8px;
        overflow: hidden;
    }
    .scan-view video {
        width: 100%;
        height: 100%;
        object-fit: cover;
    }
    /* The square to aim at: a frame inside the picture, and the picture dimmed
       outside it. */
    .scan-view::after {
        content: '';
        position: absolute;
        inset: 7.5%;
        border: 2px solid rgba(255, 255, 255, 0.9);
        border-radius: 12px;
        box-shadow: 0 0 0 100vmax rgba(0, 0, 0, 0.35);
        pointer-events: none;
    }
    .scan-error {
        margin: 0;
        color: var(--mdc-theme-error, #d32f2f);
        font-size: 0.88rem;
        line-height: 1.4;
    }
</style>
