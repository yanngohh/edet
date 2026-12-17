/**
 * **The wallet's words, one per concept, each defined once** (`lib/glossary.ts`).
 *
 * The glossary is a promise twice over: its list says which word the wallet
 * uses for a concept, and its definition is the one place that word is
 * explained. So every id carries a term and a definition in all six locales,
 * an English definition stays one line (140 characters), no string under
 * `glossary.` is left without an id nor an id without its strings, every
 * `term` an explanation points at is a glossary id, and no string of the
 * glossary names a document outside the app: the app is self-contained.
 *
 * Mutation that bites: drop an id from `GLOSSARY` (its strings are then
 * unused), point a `term` at a word the list does not have (`term="balance"`),
 * lengthen a definition past one line, or put back "(the rulebook's seat)".
 */
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

import { GLOSSARY, GLOSSARY_IDS, alphabetical, search } from '../glossary';
import enLocale from '../../locales/en.json';
import itLocale from '../../locales/it.json';
import esLocale from '../../locales/es.json';
import deLocale from '../../locales/de.json';
import frLocale from '../../locales/fr.json';
import zhLocale from '../../locales/zh.json';

type Tree = { [k: string]: string | Tree };

const HERE = dirname(fileURLToPath(import.meta.url));
const SRC = join(HERE, '..', '..');

const LOCALES: Array<[string, Tree]> = [
    ['en', enLocale as Tree],
    ['it', itLocale as Tree],
    ['es', esLocale as Tree],
    ['de', deLocale as Tree],
    ['fr', frLocale as Tree],
    ['zh', zhLocale as Tree],
];

/** The words outside the entries: the screen's own title, intro and link. */
const SCREEN_KEYS = new Set(['title', 'intro', 'see', 'search', 'noMatch']);

function text(tree: Tree, path: string): string | undefined {
    let cur: string | Tree | undefined = tree;
    for (const part of path.split('.')) {
        if (typeof cur !== 'object' || cur === null) return undefined;
        cur = cur[part];
    }
    return typeof cur === 'string' ? cur : undefined;
}

function sourceFiles(dir: string, out: string[] = []): string[] {
    for (const name of readdirSync(dir).sort()) {
        const p = join(dir, name);
        if (statSync(p).isDirectory()) {
            if (name !== 'locales' && name !== 'node_modules' && name !== '__tests__') sourceFiles(p, out);
        } else if (name.endsWith('.svelte')) {
            out.push(p);
        }
    }
    return out;
}

/**
 * Every `term` a component is handed: `term="id"`, or each string literal of a
 * `term={...}` expression. An expression with no literal in it cannot be
 * checked here, so it is reported as one.
 */
function termsUsed(): { file: string; id: string | null }[] {
    const found: { file: string; id: string | null }[] = [];
    for (const file of sourceFiles(SRC)) {
        const src = readFileSync(file, 'utf8');
        for (const m of src.matchAll(/\bterm=(?:"([^"]*)"|\{([^}]*)\})/g)) {
            const where = relative(SRC, file);
            if (m[1] !== undefined) {
                found.push({ file: where, id: m[1] });
                continue;
            }
            const literals = [...m[2].matchAll(/'([^']*)'|"([^"]*)"/g)].map((l) => l[1] ?? l[2]);
            if (literals.length === 0) found.push({ file: where, id: null });
            for (const id of literals) found.push({ file: where, id });
        }
    }
    return found;
}

describe('the glossary', () => {
    it.each(LOCALES)('gives every word a term and a definition in %s', (name, tree) => {
        const missing = GLOSSARY.flatMap((e) =>
            ['term', 'definition'].filter((f) => !(text(tree, `glossary.${e.id}.${f}`) ?? '').trim()).map((f) => `${e.id}.${f}`),
        );
        expect(missing, `${name} lacks: ${missing.join(', ')}`).toEqual([]);
        for (const k of SCREEN_KEYS) expect(text(tree, `glossary.${k}`), `${name} lacks glossary.${k}`).toBeTruthy();
    });

    it('defines each word in English in one line', () => {
        const long = GLOSSARY.map((e) => [e.id, text(enLocale as Tree, `glossary.${e.id}.definition`) ?? ''] as const).filter(
            ([, d]) => d.length > 140,
        );
        expect(long.map(([id, d]) => `${id} (${d.length})`)).toEqual([]);
    });

    it('lists each id once, and leaves no string without one', () => {
        expect(GLOSSARY.length).toBe(GLOSSARY_IDS.size);
        const strings = Object.keys((enLocale as Tree).glossary as Tree).filter((k) => !SCREEN_KEYS.has(k));
        expect([...strings].sort()).toEqual([...GLOSSARY_IDS].sort());
    });

    it.each(LOCALES)('names no document outside the app in %s', (_code, tree) => {
        // The rulebook and the paper, as each locale calls them, and a word of
        // theirs set aside in parentheses or guillemets.
        const outside = /rulebook|regolamento|reglamento|regelwerk|règlement|规则手册|paper|«\s*\w+\s*»|„\w+“/i;
        const strings = Object.values(tree.glossary as Tree).flatMap((v) => (typeof v === 'string' ? [v] : Object.values(v as Tree)));
        expect(strings.length).toBeGreaterThan(GLOSSARY.length);
        expect(strings.filter((t) => typeof t === 'string' && outside.test(t))).toEqual([]);
    });

    it('is pointed at only by words it has', () => {
        const used = termsUsed();
        // Non-vacuity: the explanations that point here.
        expect(used.length).toBeGreaterThan(20);
        const bad = used.filter((u) => u.id === null || !GLOSSARY_IDS.has(u.id));
        expect(bad.map((u) => `${u.file}: ${u.id ?? '(no literal)'}`)).toEqual([]);
    });
});

/**
 * **Help shows the words alphabetically in the member's language, and a search
 * finds a word before the lines that use it** (`alphabetical`, `search`).
 *
 * Mutation that bites: sort by id instead of the word (English "IOU" lands
 * after "Guardians" either way, but Italian "Debito" does not lead), compare
 * case- or accent-sensitively ("ecart" misses "Écart"), or drop the
 * word-first partition (a search for "debt" then opens on "Covered").
 */
describe('the glossary as Help shows it', () => {
    const termIn = (tree: Tree) => (id: string) => text(tree, `glossary.${id}.term`) ?? id;
    const definitionIn = (tree: Tree) => (id: string) => text(tree, `glossary.${id}.definition`) ?? '';

    it.each(LOCALES)('is alphabetical by the word in %s', (code, tree) => {
        const shown = alphabetical(GLOSSARY, termIn(tree), code).map((e) => termIn(tree)(e.id));
        const collator = new Intl.Collator(code, { sensitivity: 'base', numeric: true });
        expect(shown).toEqual([...shown].sort((a, b) => collator.compare(a, b)));
        expect(shown.length).toBe(GLOSSARY.length);
    });

    it('orders by the word, not by the id', () => {
        const shown = alphabetical(GLOSSARY, termIn(enLocale as Tree), 'en').map((e) => e.id);
        expect(shown[0]).toBe('acceptanceRule');
        expect(shown.indexOf('iou')).toBeLessThan(shown.indexOf('negativeDebt'));
        // The source keeps its own order.
        expect(GLOSSARY[0].id).toBe('debt');
    });

    it('finds a word before the lines that use it, whatever its case or accents', () => {
        const en = enLocale as Tree;
        const sorted = alphabetical(GLOSSARY, termIn(en), 'en');
        const debt = search(sorted, 'DEBT', termIn(en), definitionIn(en)).map((e) => e.id);
        expect(debt.slice(0, 2)).toEqual(['debt', 'negativeDebt']);
        expect(debt).toContain('default');
        const words = new Set(debt.slice(0, 2));
        expect(debt.slice(2).every((id) => !words.has(id))).toBe(true);
        expect(search(sorted, '', termIn(en), definitionIn(en))).toEqual(sorted);
        expect(search(sorted, 'no such word anywhere', termIn(en), definitionIn(en))).toEqual([]);
        const fr = frLocale as Tree;
        const accented = GLOSSARY.find((e) => /[éèêà]/.test(termIn(fr)(e.id)));
        expect(accented).toBeDefined();
        const bare = termIn(fr)(accented!.id).normalize('NFD').replace(/\p{M}/gu, '').toUpperCase();
        expect(search(GLOSSARY, bare, termIn(fr), definitionIn(fr))[0].id).toBe(accented!.id);
    });
});
