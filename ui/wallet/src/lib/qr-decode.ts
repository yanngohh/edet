/**
 * **One camera frame, decoded to the text of the QR code in it, or `null`.**
 *
 * The scanner (`QrScanner.svelte`) draws a video frame to a canvas and hands
 * the pixels here; nothing in this file touches the DOM, so the decode is
 * probed against codes the wallet itself generates (`qr-decode.test.ts`).
 * The reader is zxing-cpp's, compiled to WebAssembly (`zxing-wasm`, its
 * reader-only build). That is why the page's script policy carries
 * `'wasm-unsafe-eval'`, and it is the one thing that does: the policy allows
 * the engine to be compiled and nothing else to be evaluated.
 *
 * **The engine's `.wasm` file is served from the app itself, never a CDN.** The
 * package's own default is a CDN address; a wallet that works offline and asks
 * no third party for anything must never reach it, so `locateFile` below names
 * the file the bundler emitted, and the probe of this module records every URL
 * the reader asks for.
 *
 * A frame with no code in it, a code too damaged to correct, and one that
 * finds a code and cannot read it are the ordinary case of a camera looking at
 * a table, so all three are `null`. Anything else is a defect and is thrown: a
 * buffer that is not a frame (`RangeError`), and an engine that cannot start,
 * which the next frame tries to start again.
 */
import { prepareZXingModule, purgeZXingModule, readBarcodes } from 'zxing-wasm/reader';
import wasmUrl from 'zxing-wasm/reader/zxing_reader.wasm?url';

/** The pixels of one frame, RGBA a pixel, row by row: an `ImageData` is one. */
export interface Frame {
    data: Uint8ClampedArray;
    width: number;
    height: number;
}

/**
 * The first read starts the engine, from a path of this app. Overrides are taken
 * whole, and a module the package no longer holds is started from its CDN
 * default, so every start is prepared here.
 */
function prepare(): void {
    prepareZXingModule({
        overrides: { locateFile: (path: string, prefix: string) => (path.endsWith('.wasm') ? wasmUrl : prefix + path) },
    });
}

prepare();

/** `frame` with every transparent pixel white; the frame itself where none is. */
function onWhite(frame: Frame): Frame {
    const { data, width, height } = frame;
    let at = 3;
    while (at < data.length && data[at] !== 0) at += 4;
    if (at >= data.length) return frame;
    const opaque = data.slice();
    for (; at < opaque.length; at += 4) {
        if (opaque[at] === 0) opaque[at - 3] = opaque[at - 2] = opaque[at - 1] = 0xff;
    }
    return { data: opaque, width, height };
}

/**
 * The text of the QR code in `frame`, or `null` where there is none to read.
 *
 * QR only: a wallet code is nothing else, and a reader that also tried the
 * other formats would spend the frame's time on them. The text is the code's
 * own (`Plain`), not the engine's rendering of what it takes the content to be.
 * A frame is one read: the engine looks at the whole of it, however small the
 * code is drawn.
 */
export async function decode(frame: Frame): Promise<string | null> {
    const { width, height } = frame;
    if (frame.data.length !== width * height * 4) {
        throw new RangeError(`a ${width}x${height} frame carries ${width * height * 4} bytes, not ${frame.data.length}`);
    }
    if (width === 0 || height === 0) return null;
    try {
        const codes = await readBarcodes(onWhite(frame) as ImageData, {
            formats: ['QRCode'],
            tryHarder: true,
            maxNumberOfSymbols: 1,
            textMode: 'Plain',
        });
        return codes.find((code) => code.isValid)?.text ?? null;
    } catch (e) {
        // A module that failed to start is kept as failed; drop it, so that the
        // next frame starts it again.
        purgeZXingModule();
        prepare();
        throw e;
    }
}
