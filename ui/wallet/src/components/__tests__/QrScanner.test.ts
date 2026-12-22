/**
 * **The camera is never left on**, and a scan is dispatched once.
 *
 * Every way a scan can end stops every track of the stream: a code read, the
 * member closing it, the component going away, a failure, and a camera that
 * opens after the component is gone. jsdom has no camera, so the stream, the
 * platform detector and the decoder are doubles; what is under test is the
 * scanner's own bookkeeping, and `qr-decode.test.ts` reads the pixels.
 *
 * Mutations that bite: drop the `released` check after `getUserMedia` and the
 * late stream stays on; drop `release()` from `finish`, `cancel`, `fail` or
 * the action's `destroy` and the tracks of that ending stay on; drop both
 * `released` checks that guard a late read (after `readFrame` and in `finish`)
 * and a read that lands after the close dispatches; keep asking a detector
 * that threw and its failure is paid every frame.
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render, screen } from '@testing-library/svelte';

vi.mock('../../lib/qr-decode', () => ({ decode: vi.fn() }));

import QrScanner from '../QrScanner.svelte';
import { decode } from '../../lib/qr-decode';

const decodeMock = vi.mocked(decode);

interface Track {
    stop: ReturnType<typeof vi.fn>;
}

/** A stream of two tracks (the picture and a second one), each counting its `stop`. */
function stream(): { media: MediaStream; tracks: Track[] } {
    const tracks: Track[] = [{ stop: vi.fn() }, { stop: vi.fn() }];
    return { media: { getTracks: () => tracks } as unknown as MediaStream, tracks };
}

const getUserMedia = vi.fn();

/** Install a platform detector that reads QR codes and answers each frame from `detect`. */
function nativeDetector(detect: () => Promise<Array<{ rawValue: string }>>, formats = ['qr_code', 'ean_13']) {
    const construct = vi.fn();
    const made: Array<{ detect: ReturnType<typeof vi.fn> }> = [];
    class Detector {
        constructor(init: unknown) {
            construct(init);
            made.push(this);
        }
        static getSupportedFormats = vi.fn(async () => formats);
        detect = vi.fn(detect);
    }
    (globalThis as Record<string, unknown>).BarcodeDetector = Detector;
    return { construct, Detector, made };
}

/**
 * Wait for what the scanner has to do, asked again until it has: a test waits
 * for the event and never for a count of milliseconds, so a slow machine only
 * takes longer to pass. The bound is on a hang.
 */
const happened = (seen: () => void) => vi.waitFor(seen, { timeout: 60_000, interval: 10 });

/**
 * Give the scanner `ms` in which the thing asserted next must NOT happen. A
 * wait of this kind can only be a time, and a slow machine cannot fail it.
 */
const settle = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

vi.setConfig({ testTimeout: 90_000 });

function mount() {
    const scanned = vi.fn();
    const closed = vi.fn();
    const view = render(QrScanner, {
        props: { title: 'Scan it' },
        events: { scanned: (e: CustomEvent<string>) => scanned(e.detail), close: () => closed() },
    });
    return { ...view, scanned, closed };
}

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    getUserMedia.mockReset();
    decodeMock.mockReset();
    decodeMock.mockResolvedValue(null);
    Object.defineProperty(navigator, 'mediaDevices', { value: { getUserMedia }, configurable: true });
    vi.spyOn(HTMLMediaElement.prototype, 'play').mockResolvedValue(undefined);
    Object.defineProperty(HTMLMediaElement.prototype, 'readyState', { get: () => 4, configurable: true });
    Object.defineProperty(HTMLVideoElement.prototype, 'videoWidth', { get: () => 640, configurable: true });
    Object.defineProperty(HTMLVideoElement.prototype, 'videoHeight', { get: () => 480, configurable: true });
    const context = { drawImage: vi.fn(), getImageData: vi.fn(() => ({ data: new Uint8ClampedArray(640 * 480 * 4), width: 640, height: 480 })) };
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(context as unknown as CanvasRenderingContext2D);
    delete (globalThis as Record<string, unknown>).BarcodeDetector;
});

afterEach(() => {
    vi.restoreAllMocks();
    delete (globalThis as Record<string, unknown>).BarcodeDetector;
});

describe('the camera it asks for', () => {
    it('is the rear one at the sensor size, with no microphone', async () => {
        getUserMedia.mockResolvedValue(stream().media);
        const { unmount } = mount();
        await happened(() => expect(getUserMedia).toHaveBeenCalledTimes(1));
        expect(getUserMedia).toHaveBeenCalledWith({
            audio: false,
            video: { facingMode: 'environment', width: { ideal: 1920 }, height: { ideal: 1080 } },
        });
        unmount();
    });
});

describe('a code on the platform detector', () => {
    it('is dispatched once, and the camera is off before the next frame', async () => {
        const { media, tracks } = stream();
        getUserMedia.mockResolvedValue(media);
        const { Detector, construct } = nativeDetector(async () => [{ rawValue: '' }, { rawValue: '0xabc' }]);
        const { scanned, closed, unmount } = mount();
        await happened(() => expect(scanned).toHaveBeenCalledTimes(1));
        expect(construct).toHaveBeenCalledWith({ formats: ['qr_code'] });
        expect(scanned).toHaveBeenCalledWith('0xabc');
        expect(closed).not.toHaveBeenCalled();
        for (const t of tracks) expect(t.stop).toHaveBeenCalledTimes(1);
        expect(decodeMock).not.toHaveBeenCalled();
        expect(Detector.getSupportedFormats).toHaveBeenCalledTimes(1);
        unmount();
        for (const t of tracks) expect(t.stop).toHaveBeenCalledTimes(1);
    });

    it('is not used where it does not read QR codes', async () => {
        getUserMedia.mockResolvedValue(stream().media);
        const { construct } = nativeDetector(async () => [{ rawValue: 'native' }], ['ean_13']);
        decodeMock.mockResolvedValue('zxing');
        const { scanned, unmount } = mount();
        await happened(() => expect(scanned).toHaveBeenCalledWith('zxing'));
        expect(construct).not.toHaveBeenCalled();
        unmount();
    });

    it('gives way to the bundled decoder when it throws', async () => {
        const { media, tracks } = stream();
        getUserMedia.mockResolvedValue(media);
        const { made } = nativeDetector(async () => {
            throw new Error('Barcode Detection service unavailable.');
        });
        decodeMock.mockResolvedValueOnce(null).mockResolvedValue('zxing');
        const { scanned, unmount } = mount();
        await happened(() => expect(scanned).toHaveBeenCalledTimes(1));
        // Asked once, then left alone for the rest of the scan.
        expect(made).toHaveLength(1);
        expect(made[0].detect).toHaveBeenCalledTimes(1);
        expect(decodeMock).toHaveBeenCalledTimes(2);
        expect(scanned).toHaveBeenCalledTimes(1);
        expect(scanned).toHaveBeenCalledWith('zxing');
        for (const t of tracks) expect(t.stop).toHaveBeenCalledTimes(1);
        unmount();
    });
});

describe('a code on the bundled decoder', () => {
    it('is looked for frame after frame, dispatched once, and the camera is off', async () => {
        const { media, tracks } = stream();
        getUserMedia.mockResolvedValue(media);
        decodeMock.mockResolvedValueOnce(null).mockResolvedValueOnce(null).mockResolvedValue('0xdef');
        const { scanned, unmount } = mount();
        await happened(() => expect(scanned).toHaveBeenCalledTimes(1));
        expect(decodeMock).toHaveBeenCalledTimes(3);
        expect(decodeMock.mock.calls[0][0]).toMatchObject({ width: 640, height: 480 });
        expect(scanned).toHaveBeenCalledTimes(1);
        expect(scanned).toHaveBeenCalledWith('0xdef');
        for (const t of tracks) expect(t.stop).toHaveBeenCalledTimes(1);
        unmount();
    });

    it('is not asked for before the video holds a frame', async () => {
        getUserMedia.mockResolvedValue(stream().media);
        Object.defineProperty(HTMLMediaElement.prototype, 'readyState', { get: () => 0, configurable: true });
        decodeMock.mockResolvedValue('0xdef');
        const { scanned, unmount } = mount();
        await settle(350);
        expect(decodeMock).not.toHaveBeenCalled();
        expect(scanned).not.toHaveBeenCalled();
        unmount();
    });

    it('stops the camera and says so when the decoder fails', async () => {
        const { media, tracks } = stream();
        getUserMedia.mockResolvedValue(media);
        decodeMock.mockRejectedValue(new RangeError('a bad frame'));
        const { scanned, unmount } = mount();
        await happened(() => expect(screen.getByText(/Camera unavailable \(a bad frame\)/)).toBeTruthy());
        expect(scanned).not.toHaveBeenCalled();
        for (const t of tracks) expect(t.stop).toHaveBeenCalledTimes(1);
        unmount();
        for (const t of tracks) expect(t.stop).toHaveBeenCalledTimes(1);
    });
});

describe('every other ending', () => {
    it('the member closing it stops the camera and dispatches close, and no code lands after it', async () => {
        const { media, tracks } = stream();
        getUserMedia.mockResolvedValue(media);
        let resolveFrame: (codes: Array<{ rawValue: string }>) => void = () => {};
        const { made } = nativeDetector(() => new Promise((resolve) => (resolveFrame = resolve)));
        const { scanned, closed, unmount } = mount();
        // A read is in flight when the member closes it.
        await happened(() => expect(made[0]?.detect).toHaveBeenCalledTimes(1));
        await fireEvent.click(screen.getByText('Cancel'));
        expect(closed).toHaveBeenCalledTimes(1);
        for (const t of tracks) expect(t.stop).toHaveBeenCalledTimes(1);
        // The read that was in flight when it was closed answers late.
        resolveFrame([{ rawValue: '0xlate' }]);
        await settle(250);
        expect(scanned).not.toHaveBeenCalled();
        unmount();
    });

    it('the member closing it while the bundled decoder is still reading: no code lands after it', async () => {
        const { media, tracks } = stream();
        getUserMedia.mockResolvedValue(media);
        let resolveFrame: (text: string | null) => void = () => {};
        decodeMock.mockReturnValue(new Promise((resolve) => (resolveFrame = resolve)));
        const { scanned, closed, unmount } = mount();
        await happened(() => expect(decodeMock).toHaveBeenCalledTimes(1));
        await fireEvent.click(screen.getByText('Cancel'));
        expect(closed).toHaveBeenCalledTimes(1);
        for (const t of tracks) expect(t.stop).toHaveBeenCalledTimes(1);
        // The frame that was being read when it was closed answers late.
        resolveFrame('0xlate');
        await settle(250);
        expect(scanned).not.toHaveBeenCalled();
        expect(decodeMock).toHaveBeenCalledTimes(1);
        unmount();
    });

    it('the component going away stops the camera', async () => {
        const { media, tracks } = stream();
        getUserMedia.mockResolvedValue(media);
        const { unmount, scanned } = mount();
        // The camera is open and frames are being read.
        await happened(() => expect(decodeMock).toHaveBeenCalled());
        for (const t of tracks) expect(t.stop).not.toHaveBeenCalled();
        unmount();
        for (const t of tracks) expect(t.stop).toHaveBeenCalledTimes(1);
        const read = decodeMock.mock.calls.length;
        await settle(250);
        expect(decodeMock.mock.calls.length, 'no frame is read after it went').toBe(read);
        expect(scanned).not.toHaveBeenCalled();
    });

    it('a camera that opens after the component is gone is stopped at once and never played', async () => {
        const { media, tracks } = stream();
        let open: (m: MediaStream) => void = () => {};
        getUserMedia.mockReturnValue(new Promise((resolve) => (open = resolve)));
        const { unmount, scanned } = mount();
        await happened(() => expect(getUserMedia).toHaveBeenCalledTimes(1));
        unmount();
        expect(tracks[0].stop).not.toHaveBeenCalled();
        open(media);
        await happened(() => {
            for (const t of tracks) expect(t.stop).toHaveBeenCalledTimes(1);
        });
        await settle(250);
        for (const t of tracks) expect(t.stop).toHaveBeenCalledTimes(1);
        expect(HTMLMediaElement.prototype.play).not.toHaveBeenCalled();
        expect(decodeMock).not.toHaveBeenCalled();
        expect(scanned).not.toHaveBeenCalled();
    });

    it('a camera that opens after the member closed it is stopped at once', async () => {
        const { media, tracks } = stream();
        let open: (m: MediaStream) => void = () => {};
        getUserMedia.mockReturnValue(new Promise((resolve) => (open = resolve)));
        const { unmount, closed } = mount();
        await happened(() => expect(getUserMedia).toHaveBeenCalledTimes(1));
        await fireEvent.click(screen.getByText('Cancel'));
        expect(closed).toHaveBeenCalledTimes(1);
        open(media);
        await happened(() => {
            for (const t of tracks) expect(t.stop).toHaveBeenCalledTimes(1);
        });
        unmount();
    });
});

describe('a camera that cannot be had', () => {
    it('says what the browser said when permission is refused', async () => {
        getUserMedia.mockRejectedValue(Object.assign(new Error('Permission denied'), { name: 'NotAllowedError' }));
        const { unmount } = mount();
        await happened(() =>
            expect(screen.getByText('Camera unavailable (Permission denied) — type or paste the address instead.')).toBeTruthy(),
        );
        unmount();
    });

    it('says so when the device has no camera API', async () => {
        Object.defineProperty(navigator, 'mediaDevices', { value: undefined, configurable: true });
        const { unmount, closed } = mount();
        await happened(() =>
            expect(screen.getByText(/^Camera unavailable \(.+\) — type or paste the address instead\.$/)).toBeTruthy(),
        );
        await fireEvent.click(screen.getByText('Cancel'));
        expect(closed).toHaveBeenCalledTimes(1);
        unmount();
    });

    it('stops the stream it did get when the video will not play', async () => {
        const { media, tracks } = stream();
        getUserMedia.mockResolvedValue(media);
        vi.spyOn(HTMLMediaElement.prototype, 'play').mockRejectedValue(Object.assign(new Error('not allowed'), { name: 'NotAllowedError' }));
        const { unmount } = mount();
        await happened(() => expect(screen.getByText(/Camera unavailable \(not allowed\)/)).toBeTruthy());
        for (const t of tracks) expect(t.stop).toHaveBeenCalledTimes(1);
        unmount();
    });
});
