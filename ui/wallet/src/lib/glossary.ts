/**
 * **The wallet's words: one per concept, each defined once.**
 *
 * Help → Glossary shows them alphabetically by the word in the member's language
 * (`alphabetical`), and a search narrows them (`search`); the order below is
 * only the source's. Each id keys
 * `glossary.<id>.term` and `glossary.<id>.definition` in the locale files, and
 * a `term` prop on `StatCard` or `Explain` names one, so an opened explanation
 * can point at its word. **The app is self-contained**: a definition says
 * what the word means here, and names no document outside the app.
 *
 * `scripts/vocabulary-check.py` holds the other half: the words each concept
 * no longer goes by, per locale.
 */

export interface GlossaryEntry {
    id: string;
}

export const GLOSSARY: readonly GlossaryEntry[] = [
    { id: 'debt' },
    { id: 'negativeDebt' },
    { id: 'part' },
    { id: 'covered' },
    { id: 'iou' },
    { id: 'capacity' },
    { id: 'standing' },
    { id: 'stake' },
    { id: 'seed' },
    { id: 'seedMember' },
    { id: 'standBehind' },
    { id: 'newcomer' },
    { id: 'freeActions' },
    { id: 'bond' },
    { id: 'default' },
    { id: 'carriedOver' },
    { id: 'share' },
    { id: 'owedBack' },
    { id: 'reserve' },
    { id: 'beneficiaries' },
    { id: 'dueDate' },
    { id: 'term' },
    { id: 'day' },
    { id: 'coverHorizon' },
    { id: 'pass' },
    { id: 'count' },
    { id: 'coverWindow' },
    { id: 'paysDown' },
    { id: 'acceptanceRule' },
    { id: 'risk' },
    { id: 'account' },
    { id: 'suspended' },
    { id: 'contract' },
    { id: 'validator' },
    { id: 'corridor' },
    { id: 'guardians' },
];

export const GLOSSARY_IDS: ReadonlySet<string> = new Set(GLOSSARY.map((e) => e.id));

/** The element id a glossary entry renders under, so Help can scroll to it. */
export function glossaryAnchor(id: string): string {
    return `glossary-${id}`;
}

/**
 * **The entries in the order Help shows them: alphabetical by the word itself**,
 * as the member's language spells and sorts it (`Intl.Collator` of that
 * locale, which orders Chinese by its reading), so a word is found where the
 * alphabet puts it. Two words that compare equal keep their ids' order.
 */
export function alphabetical(
    entries: readonly GlossaryEntry[],
    term: (id: string) => string,
    locale: string | null | undefined,
): GlossaryEntry[] {
    let collator: Intl.Collator;
    try {
        collator = new Intl.Collator(locale ?? undefined, { sensitivity: 'base', numeric: true });
    } catch {
        collator = new Intl.Collator(undefined, { sensitivity: 'base', numeric: true });
    }
    return [...entries].sort((a, b) => collator.compare(term(a.id), term(b.id)) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
}

/** `text` as a search compares it: lower case, accents dropped. */
function fold(text: string): string {
    return text.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();
}

/**
 * **What a search for `query` shows, in order**: the entries (already in
 * Help's order) holding every word of the query, those whose WORD holds them
 * before those found only in their definition, since a member searching
 * "debt" is looking for the word before the lines that use it. Case and
 * accents are ignored; an empty query shows everything.
 */
export function search(
    entries: readonly GlossaryEntry[],
    query: string,
    term: (id: string) => string,
    definition: (id: string) => string,
): GlossaryEntry[] {
    const words = fold(query).split(/\s+/).filter(Boolean);
    if (words.length === 0) return [...entries];
    const named: GlossaryEntry[] = [];
    const defined: GlossaryEntry[] = [];
    for (const e of entries) {
        const word = fold(term(e.id));
        if (words.every((w) => word.includes(w))) named.push(e);
        else if (words.every((w) => word.includes(w) || fold(definition(e.id)).includes(w))) defined.push(e);
    }
    return [...named, ...defined];
}
