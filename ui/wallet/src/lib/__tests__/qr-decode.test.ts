/**
 * The scanner's decoder, probed against the codes the wallet itself shows.
 *
 * Each case encodes a payload with `qrcode` (what `QrCodeDisplay` draws),
 * renders its modules to pixels at the floor the display keeps (four pixels a
 * module, a quiet zone round it) and asks `decode` for the text back, once as
 * drawn and once as a camera hands it over. A decoder that returned nothing,
 * or the wrong text, or only the short codes, fails here; a frame with nothing
 * in it must come back `null` and not throw.
 *
 * The payloads carry hashes and keys that look like what they are: a hex
 * string of one byte repeated is a pattern a finder-pattern search mistakes
 * for a finder pattern, and no wallet code is one.
 *
 * The reader is a WebAssembly module the page fetches from itself. Under Node
 * there is no page, so `fetch` is a double that answers the engine's own file
 * from `node_modules`, refuses every other URL and records what it was asked:
 * the last probe holds the module to asking for that file and nothing else.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import QRCode from 'qrcode';
import { sha256 } from '@noble/hashes/sha2';
import { readBarcodes } from 'zxing-wasm/reader';
import wasmUrl from 'zxing-wasm/reader/zxing_reader.wasm?url';
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest';

import { asKey, asMember } from '../api';
import { bytesToHex, derivePublicKey, hexToBytes, signDigest } from '../crypto';
import { addressOfKey, buildAdmitQrPayload, buildPayQrPayload, inviteMessage, MAX_PAY_HUBS, type Invite } from '../invite';
import { buildNetworkCode } from '../networks';
import { encodeOffer, offerTx, type Offer } from '../offer';
import { buildRecoveryRequest, RECOVERY_QR_VALIDATORS, signAssent, type RecoveryRequest } from '../recovery';
import { txDigestLocal } from '../txdigest';
import { decode, type Frame } from '../qr-decode';

// The engine itself, counted: a frame is one read, never a second one.
vi.mock('zxing-wasm/reader', async (importOriginal) => {
    const real = await importOriginal<typeof import('zxing-wasm/reader')>();
    return { ...real, readBarcodes: vi.fn(real.readBarcodes) };
});

type Level = 'L' | 'M' | 'Q' | 'H';

const PX_PER_MODULE = 4;
const QUIET_MODULES = 4;

// ------------------------------------------------------------------ frames --

/** A frame of `width` x `height` opaque pixels, all one grey. */
function plain(width: number, height: number, grey: number): Frame {
    const data = new Uint8ClampedArray(width * height * 4);
    for (let i = 0; i < data.length; i += 4) {
        data[i] = data[i + 1] = data[i + 2] = grey;
        data[i + 3] = 255;
    }
    return { data, width, height };
}

/** Paint a `size` square of `grey` with its corner at (x, y). */
function fill(frame: Frame, x: number, y: number, size: number, grey: number): void {
    for (let r = y; r < y + size; r++) {
        for (let c = x; c < x + size; c++) {
            const at = (r * frame.width + c) * 4;
            frame.data[at] = frame.data[at + 1] = frame.data[at + 2] = grey;
        }
    }
}

/** The code for `text`, drawn into a white frame of `width` x `height` with its quiet zone's corner at (left, top). */
function drawInto(
    text: string,
    level: Level,
    width: number,
    height: number,
    left: number,
    top: number,
    px = PX_PER_MODULE,
): { frame: Frame; version: number } {
    const code = QRCode.create(text, { errorCorrectionLevel: level });
    const n = code.modules.size;
    const frame = plain(width, height, 255);
    for (let row = 0; row < n; row++) {
        for (let col = 0; col < n; col++) {
            if (!code.modules.get(row, col)) continue;
            fill(frame, left + (QUIET_MODULES + col) * px, top + (QUIET_MODULES + row) * px, px, 0);
        }
    }
    return { frame, version: code.version };
}

/** The code for `text` and nothing else: modules of `px` pixels, then a quiet zone of four. */
function render(text: string, level: Level, px = PX_PER_MODULE): { frame: Frame; version: number } {
    const side = (QRCode.create(text, { errorCorrectionLevel: level }).modules.size + 2 * QUIET_MODULES) * px;
    return drawInto(text, level, side, side, 0, 0, px);
}

/** A reproducible stream of numbers in [0, 1) (mulberry32), so a noise frame is the same frame every run. */
function prng(seed: number): () => number {
    let a = seed >>> 0;
    return () => {
        a = (a + 0x6d2b79f5) >>> 0;
        let t = a;
        t = Math.imul(t ^ (t >>> 15), t | 1);
        t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
        return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
}

function noise(width: number, height: number, seed: number): Frame {
    const next = prng(seed);
    const frame = plain(width, height, 0);
    for (let i = 0; i < frame.data.length; i += 4) {
        frame.data[i] = frame.data[i + 1] = frame.data[i + 2] = Math.floor(next() * 256);
    }
    return frame;
}

const CAMERA_W = 960;
const CAMERA_H = 540;

/**
 * The frame a camera would hand over for `shown`: the code drawn into a frame
 * of 960 x 540 so that it fills `share` of its height, turned by `degrees`,
 * dimmed, blurred by a pixel and sampled with a little noise (`seed`). The
 * display draws exact modules; a camera never sees them so.
 */
function photograph(shown: Frame, share: number, degrees: number, seed: number): Frame {
    const scale = (share * CAMERA_H) / shown.height;
    const cos = Math.cos((degrees * Math.PI) / 180);
    const sin = Math.sin((degrees * Math.PI) / 180);
    const SUB = 3;
    const sampled = new Float32Array(CAMERA_W * CAMERA_H);
    for (let y = 0; y < CAMERA_H; y++) {
        for (let x = 0; x < CAMERA_W; x++) {
            let sum = 0;
            for (let sy = 0; sy < SUB; sy++) {
                for (let sx = 0; sx < SUB; sx++) {
                    const dx = x + (sx + 0.5) / SUB - CAMERA_W / 2;
                    const dy = y + (sy + 0.5) / SUB - CAMERA_H / 2;
                    const u = Math.floor((cos * dx + sin * dy) / scale + shown.width / 2);
                    const v = Math.floor((-sin * dx + cos * dy) / scale + shown.height / 2);
                    const inside = u >= 0 && u < shown.width && v >= 0 && v < shown.height;
                    sum += inside ? shown.data[(v * shown.width + u) * 4] : 255;
                }
            }
            sampled[y * CAMERA_W + x] = (sum / (SUB * SUB)) * 0.85 + 20;
        }
    }
    const next = prng(seed);
    const frame = plain(CAMERA_W, CAMERA_H, 0);
    for (let y = 0; y < CAMERA_H; y++) {
        for (let x = 0; x < CAMERA_W; x++) {
            let sum = 0;
            let taps = 0;
            for (let dy = -1; dy <= 1; dy++) {
                for (let dx = -1; dx <= 1; dx++) {
                    const xx = x + dx;
                    const yy = y + dy;
                    if (xx < 0 || yy < 0 || xx >= CAMERA_W || yy >= CAMERA_H) continue;
                    sum += sampled[yy * CAMERA_W + xx];
                    taps++;
                }
            }
            const at = (y * CAMERA_W + x) * 4;
            frame.data[at] = frame.data[at + 1] = frame.data[at + 2] = sum / taps + (next() - 0.5) * 16;
        }
    }
    return frame;
}

// ---------------------------------------------------------------- payloads --

const CHAIN = 'edet-lan';
const SECRET = new Uint8Array(32).fill(5);
const KEY_HEX = bytesToHex(Uint8Array.from(derivePublicKey(SECRET)));
const ADDRESS = addressOfKey(CHAIN, KEY_HEX);

/** 32 bytes that look like a hash, the same every run. */
const digest = (label: string): string => bytesToHex(sha256(new TextEncoder().encode(label)));
const FP = digest('validator set');
const VALIDATOR_KEY = bytesToHex(Uint8Array.from(derivePublicKey(sha256(new TextEncoder().encode('validator')))));

/** The "pay me" invitation as `MyWallet` mints it, with a fixed nonce so the code is the same every run. */
function invitation(): Invite {
    const nonceHex = digest('nonce').slice(0, 32);
    const notAfterSecs = 1_900_000_000;
    return {
        keyHex: KEY_HEX,
        notAfterSecs,
        nonceHex,
        signatureHex: bytesToHex(Uint8Array.from(signDigest(inviteMessage(CHAIN, KEY_HEX, notAfterSecs, nonceHex), SECRET))),
    };
}

/** The most the pay code names: eight hubs, an origin key and a set. */
const HUBS = Array.from({ length: MAX_PAY_HUBS }, (_, i) => `community-ledger-${i + 1}`);

/** A signed buyer's code. */
function offer(over: Partial<Offer>): string {
    const base: Offer = {
        chainId: CHAIN,
        seller: asMember(3),
        buyerKeyHex: KEY_HEX,
        amount: 50.25,
        maturityEpochs: 30,
        arb: null,
        nonce: Array.from(sha256(new TextEncoder().encode('offer nonce')).slice(0, 16)),
        notAfterEpoch: 20_700,
        signature: [],
        ...over,
    };
    const signed = txDigestLocal(base.chainId, offerTx(base), base.nonce, base.notAfterEpoch);
    return encodeOffer({ ...base, signature: signDigest(signed, SECRET) });
}

/** A new set of `n` validators, each at the ledger's ceiling on one validator's power (three bytes of it). */
const NEW_SET = (n: number) =>
    Array.from({ length: n }, (_, i) => ({ key: digest(`validator ${i}`), power: 1_000_000 })).sort((a, b) =>
        a.key < b.key ? -1 : 1,
    );

/** The longest request a recovery publishes for a set of four: chain ids at the wallet's 64-character bound, the largest height and day a double holds. */
const LONG_REQUEST: RecoveryRequest = {
    from: 'north-valley-credit-union-ledger-' + 'a'.repeat(31),
    height: Number.MAX_SAFE_INTEGER,
    appHash: digest('app hash'),
    to: 'north-valley-credit-union-ledger-' + 'b'.repeat(31),
    fingerprint: digest('new set'),
    set: NEW_SET(4),
    day: Number.MAX_SAFE_INTEGER,
};

interface Case {
    name: string;
    text: string;
    /** The level `QrCodeDisplay` is given where the wallet shows this code, if it shows it. */
    shown?: Level;
}

const CASES: Case[] = [
    { name: 'a member address', text: ADDRESS, shown: 'M' },
    { name: 'a join key', text: buildAdmitQrPayload(CHAIN, KEY_HEX), shown: 'M' },
    { name: 'a validator key', text: VALIDATOR_KEY },
    { name: 'a network code', text: buildNetworkCode(CHAIN, ['http://192.168.1.141:7001', 'http://192.168.1.141:7002'], FP) },
    {
        name: 'a network code of eight nodes',
        text: buildNetworkCode(
            CHAIN,
            Array.from({ length: 8 }, (_, i) => `https://validator-${i + 1}.community.example.org:7001`),
            FP,
        ),
    },
    { name: 'a pay invitation', text: buildPayQrPayload(CHAIN, ADDRESS, invitation(), FP), shown: 'L' },
    { name: 'a pay invitation naming eight hubs and an origin', text: buildPayQrPayload(CHAIN, ADDRESS, invitation(), FP, HUBS, digest('origin')), shown: 'L' },
    { name: 'a buyer code', text: offer({}), shown: 'L' },
    {
        name: 'a buyer code naming a panel',
        text: offer({
            seller: asKey(Array.from(hexToBytes(VALIDATOR_KEY))),
            arb: { arbiters: [4, 5, 6, 7, 8], quorum: 3, window_epochs: 10, award_cap: 40 },
        }),
        shown: 'L',
    },
    {
        name: 'a recovery request',
        text: buildRecoveryRequest({ from: CHAIN, height: 4242, appHash: digest('app hash'), to: 'edet-lan-2', fingerprint: digest('new set'), set: NEW_SET(4), day: 20734 }),
    },
    { name: 'the longest recovery request', text: buildRecoveryRequest(LONG_REQUEST) },
    { name: 'a recovery assent', text: signAssent(LONG_REQUEST, 2_147_483_647, SECRET), shown: 'L' },
];

const LEVELS: Level[] = ['L', 'M'];

// ------------------------------------------------------------------ engine --

/** The engine's file, from the package that ships it. */
const WASM_FILE = readFileSync(createRequire(import.meta.url).resolve('zxing-wasm/reader/zxing_reader.wasm'));

/** Every URL the module has asked `fetch` for, in order. */
const asked: string[] = [];

/** `fetch` as the app answers it: the engine's file at the URL the bundler gave it, a refusal anywhere else. */
async function app(input: RequestInfo | URL): Promise<Response> {
    const url = String(input);
    asked.push(url);
    if (url !== wasmUrl) throw new TypeError(`${url} is not served by the app`);
    return new Response(WASM_FILE, { headers: { 'content-type': 'application/wasm' } });
}

beforeAll(() => {
    vi.stubGlobal('fetch', app);
});

afterAll(() => {
    vi.unstubAllGlobals();
});

// ------------------------------------------------------------------ probes --

describe('the decoder reads the codes the wallet shows', () => {
    for (const c of CASES) {
        const levels = c.shown && !LEVELS.includes(c.shown) ? [...LEVELS, c.shown] : LEVELS;
        it.each(levels)(`${c.name}, level %s`, async (level) => {
            expect(await decode(render(c.text, level).frame)).toBe(c.text);
        });
    }

    it('reads each code at the level its display uses', async () => {
        const shown = CASES.filter((c) => c.shown);
        expect(shown.length).toBeGreaterThanOrEqual(7);
        for (const c of shown) expect(await decode(render(c.text, c.shown!).frame), c.name).toBe(c.text);
    });

    it('covers dense codes, past the versions that carry version information', () => {
        const versions = CASES.map((c) => render(c.text, c.shown ?? 'L').version);
        expect(Math.max(...versions)).toBeGreaterThanOrEqual(15);
        expect(Math.min(...versions)).toBeLessThanOrEqual(4);
        expect(versions.filter((v) => v >= 11).length).toBeGreaterThanOrEqual(4);
    });

    it('reads the widest code the wallet draws on the first pass', async () => {
        const widest = CASES.map((c) => ({ c, ...render(c.text, c.shown ?? 'L') })).sort((a, b) => b.version - a.version)[0];
        expect(widest.version).toBeGreaterThanOrEqual(15);
        vi.mocked(readBarcodes).mockClear();
        expect(await decode(widest.frame), widest.c.name).toBe(widest.c.text);
        expect(readBarcodes).toHaveBeenCalledTimes(1);
    });

    it('reads a sharp code whose data holds a false finder pattern', async () => {
        // The buyer's code of the offer tests, a sequential nonce and all: at
        // level L and at M a run of its data near the middle of the code looks
        // as much like a finder pattern as the real bottom-left one, and a
        // reader that takes the wrong three corners reads nothing.
        const text = offer({ nonce: Array.from({ length: 16 }, (_, i) => i + 1) });
        for (const level of LEVELS) expect(await decode(render(text, level).frame), level).toBe(text);
    });

    it('finds a code anywhere in a large frame: the whole frame is read, not a crop', async () => {
        const text = CASES[5].text;
        for (const [left, top] of [
            [0, 0],
            [600, 20],
            [18, 190],
            [610, 195],
        ]) {
            expect(await decode(drawInto(text, 'L', 960, 540, left, top).frame), `at ${left},${top}`).toBe(text);
        }
    });

    it('reads a code on a grey ground and in uneven light', async () => {
        const { frame } = render(ADDRESS, 'M');
        for (let i = 0; i < frame.data.length; i += 4) {
            const x = (i / 4) % frame.width;
            // A dark code on a mid grey, with the light falling off to the right.
            const lit = frame.data[i] === 255 ? 200 : 40;
            frame.data[i] = frame.data[i + 1] = frame.data[i + 2] = Math.round(lit * (1 - (0.35 * x) / frame.width));
        }
        expect(await decode(frame)).toBe(ADDRESS);
    });

    it('treats a transparent pixel as white', async () => {
        const { frame } = render(ADDRESS, 'M');
        for (let i = 0; i < frame.data.length; i += 4) {
            if (frame.data[i] === 255) {
                frame.data[i] = frame.data[i + 1] = frame.data[i + 2] = 0;
                frame.data[i + 3] = 0;
            }
        }
        expect(await decode(frame)).toBe(ADDRESS);
    });
});

describe('the decoder reads a sharp code of every size the display could draw', () => {
    const VERSIONS = Array.from({ length: 22 }, (_, i) => 6 + i);
    const PIXELS = Array.from({ length: 9 }, (_, i) => 4 + i);

    /** Hash-like text, the same every run, and longer than any code here holds. */
    const stream = Array.from({ length: 48 }, (_, i) => digest(`sweep ${i}`)).join('');

    /** The most of `stream` that `version` holds at `level`: the code with no room left in it. */
    function filling(version: number, level: Level): string {
        const versionOf = (n: number): number => {
            try {
                return QRCode.create(stream.slice(0, n), { errorCorrectionLevel: level }).version;
            } catch {
                return Infinity;
            }
        };
        let lo = 1;
        let hi = stream.length;
        while (lo < hi) {
            const mid = (lo + hi + 1) >> 1;
            if (versionOf(mid) <= version) lo = mid;
            else hi = mid - 1;
        }
        return stream.slice(0, lo);
    }

    // A sharp, evenly sampled code is the case a finder-pattern search can get
    // wrong at any size, a screen held close to the camera being one: every
    // version from 6 to 27 is drawn exactly and read at every size from the
    // display's floor to three times it.
    for (const level of LEVELS) {
        it.each(VERSIONS)(`version %i at level ${level}, ${PIXELS[0]} to ${PIXELS[PIXELS.length - 1]} pixels a module`, async (version) => {
            const text = filling(version, level);
            const unread: number[] = [];
            for (const px of PIXELS) {
                const drawn = render(text, level, px);
                expect(drawn.version).toBe(version);
                if ((await decode(drawn.frame)) !== text) unread.push(px);
            }
            expect(unread, 'pixels a module that read nothing, or the wrong text').toEqual([]);
        });
    }
});

describe('the decoder reads the codes as a camera sees them', () => {
    // The scanner looks again ten times a second, so what matters is that a
    // code is read within a few frames and that no frame reads it WRONG.
    const FRAMES = 3;
    for (const c of CASES) {
        it(`${c.name}`, async () => {
            const shown = render(c.text, c.shown ?? 'L').frame;
            const seen: Array<string | null> = [];
            for (let i = 0; i < FRAMES; i++) seen.push(await decode(photograph(shown, 0.75, i - 1, 1 + i)));
            for (const text of seen) expect(text === null || text === c.text, `read ${text}`).toBe(true);
            expect(seen.filter((text) => text === c.text).length).toBeGreaterThanOrEqual(2);
        });
    }
});

describe('the decoder reads nothing where there is nothing to read', () => {
    it('gives null for a blank frame, white, black and grey', async () => {
        for (const grey of [255, 0, 128]) expect(await decode(plain(640, 480, grey))).toBeNull();
    });

    it('gives null for a frame with no pixels', async () => {
        expect(await decode({ data: new Uint8ClampedArray(0), width: 0, height: 0 })).toBeNull();
    });

    it('gives null for noise, whatever the noise', async () => {
        for (let seed = 1; seed <= 12; seed++) expect(await decode(noise(320, 240, seed)), `seed ${seed}`).toBeNull();
    });

    it('gives null for a frame of stripes that looks like a finder pattern and is not one', async () => {
        const frame = plain(300, 300, 255);
        for (let r = 0; r < 300; r += 24) fill(frame, 0, r, 12, 0);
        for (let c = 0; c < 300; c += 24) fill(frame, c, 0, 12, 0);
        expect(await decode(frame)).toBeNull();
    });

    it('gives null for a code damaged past what it corrects', async () => {
        const { frame } = render(CASES[5].text, 'L');
        const side = frame.width;
        const quiet = QUIET_MODULES * PX_PER_MODULE;
        // Invert the lower half of the data area, clear of the finder patterns: far more than level L restores.
        for (let r = Math.floor(side * 0.55); r < side - quiet; r++) {
            for (let c = quiet + 10 * PX_PER_MODULE; c < side - quiet; c++) {
                const at = (r * side + c) * 4;
                frame.data[at] = frame.data[at + 1] = frame.data[at + 2] = 255 - frame.data[at];
            }
        }
        expect(await decode(frame)).toBeNull();
    });

    it('gives null for a code with one finder pattern gone', async () => {
        const { frame } = render(ADDRESS, 'M');
        fill(frame, QUIET_MODULES * PX_PER_MODULE, QUIET_MODULES * PX_PER_MODULE, 7 * PX_PER_MODULE, 255);
        expect(await decode(frame)).toBeNull();
    });

    it('throws for a buffer that is not a frame of the size it says', async () => {
        await expect(decode({ data: new Uint8ClampedArray(12), width: 2, height: 2 })).rejects.toThrow(RangeError);
    });
});

describe('the reader stays inside the app', () => {
    // A module of its own for each probe: the package keeps the started
    // engine, and a started engine fetches nothing.
    async function fresh(): Promise<typeof decode> {
        vi.resetModules();
        vi.stubGlobal('fetch', app);
        asked.length = 0;
        return (await import('../qr-decode')).decode;
    }

    it('asks for its own file at the app\'s path, and for nothing else', async () => {
        const read = await fresh();
        expect(await read(render(ADDRESS, 'M').frame)).toBe(ADDRESS);
        expect(asked).toEqual([wasmUrl]);
        expect(wasmUrl).toMatch(/\.wasm$/);
        expect(new URL(wasmUrl, 'https://app.invalid').origin, 'a path of the page, no host').toBe('https://app.invalid');
        // Started once, kept for the next frame.
        expect(await read(render(ADDRESS, 'L').frame)).toBe(ADDRESS);
        expect(asked).toEqual([wasmUrl]);
    });

    it('starts again after a start that failed, from the same place', async () => {
        const read = await fresh();
        const quiet = vi.spyOn(console, 'error').mockImplementation(() => {});
        vi.stubGlobal('fetch', async (input: RequestInfo | URL) => {
            asked.push(String(input));
            throw new TypeError('offline');
        });
        try {
            await expect(read(render(ADDRESS, 'M').frame)).rejects.toThrow();
        } finally {
            quiet.mockRestore();
        }
        vi.stubGlobal('fetch', app);
        expect(await read(render(ADDRESS, 'M').frame)).toBe(ADDRESS);
        // Asked again, and for the one file: a purge that forgot the app's
        // address would start the engine from the package's default.
        expect(asked.length).toBeGreaterThanOrEqual(2);
        expect(new Set(asked)).toEqual(new Set([wasmUrl]));
    });
});

/**
 * **The largest new set a recovery request carries as one QR the scanner
 * reads**, measured: the longest request (`LONG_REQUEST`'s chain ids, height
 * and day) with every validator at the ledger's ceiling on one validator's
 * power, drawn at level L (the most a code holds) at the display's floor and
 * photographed as the camera probes above photograph a code. `RECOVERY_QR_VALIDATORS`
 * validators are read; one more is not, and five past that no longer fit a
 * QR at all. What the runbook and `genesis recover` say rests on this
 * (`attest.rs::RECOVERY_QR_VALIDATORS`); a decoder that reads more, or less,
 * fails here and the bound is measured again.
 */
describe('a recovery request carrying its set', () => {
    const request = (n: number) => buildRecoveryRequest({ ...LONG_REQUEST, set: NEW_SET(n) });
    const throughTheCamera = async (text: string) => {
        const shown = render(text, 'L').frame;
        const seen: Array<string | null> = [];
        for (let i = 0; i < 3; i++) seen.push(await decode(photograph(shown, 0.75, i - 1, 1 + i)));
        return seen;
    };

    it(`is read as one QR up to ${RECOVERY_QR_VALIDATORS} validators, and not one more`, async () => {
        const most = request(RECOVERY_QR_VALIDATORS);
        expect(await decode(render(most, 'L').frame)).toBe(most);
        const seen = await throughTheCamera(most);
        for (const text of seen) expect(text === null || text === most, `read ${text}`).toBe(true);
        expect(seen).toContain(most);

        const more = request(RECOVERY_QR_VALIDATORS + 1);
        const unread = await throughTheCamera(more);
        for (const text of unread) expect(text === null || text === more, `read ${text}`).toBe(true);
        expect(unread).not.toContain(more);
        expect(() => QRCode.create(request(RECOVERY_QR_VALIDATORS + 6), { errorCorrectionLevel: 'L' })).toThrow();
    }, 120_000);
});
