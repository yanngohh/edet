#!/usr/bin/env python3
r"""Gate the prose's vocabulary: covered and uncovered, never seeded and unseeded;
and in the wallet, one word for each concept.

The seed is the SOURCE: a seed member, a seed arc, the external seed, a
`SeedAmendment`. What it stands behind is COVERED and the rest is UNCOVERED,
an IOU on the seller's own signature; the time bound is the cover horizon.
"Seeded credit" and "the unseeded tier" say the same thing in a second
vocabulary, and two vocabularies for one concept are how a reader of the paper
and a reader of the wallet come to believe there are two mechanisms. CLAUDE.md
states the rule beside "negative debt, never money"; this holds it where a
reader meets the words.

What it reads: the paper's sections, README.md, CLAUDE.md, the rulebook,
the wallet's English copy, the civitas brief and the player's README; and,
for the table below, the wallet's six locale files. Nothing else under
`crates/` or `ui/*/src`: the swarm and civitas draw their worlds from a
seeded random stream and the word is right there, and the code's identifiers
are held by the compiler and the gates that compare both sides of a wire.

What it exempts: exactly one line, the sentence in CLAUDE.md that states the
rule, which has to name the words it forbids.

**The wallet's words** (`ui/wallet/src/lib/glossary.ts`). The six locale
files name each concept with ONE word, defined once in the glossary, so a
second word for a concept is how a member comes to believe there are two
mechanisms. `RETIRED` lists, per locale, the words a concept no longer goes
by, each tagged with the concept it was retired from; every locale string is
read with its `{placeholders}` stripped, case-insensitively, a Latin-script
word matched whole. It reads the six locale files only: the paper, the
rulebook and the README keep the protocol's own vocabulary (leg, levy,
mirror, row, epoch), which the wallet translates.

What it exempts there: `EXEMPT`, by key and concept, and nothing else — the
glossary definitions that name the rulebook's word for what the wallet calls
otherwise, the Network page's own epoch figure, the two field labels shown
only on a chain whose epoch is not a day, and the two "one per line" labels,
whose word for a line of text is the row's.

Two modes, matching `rulebook-check.py`:
  * default: report (`python3 scripts/vocabulary-check.py`).
  * `--check`: exit 1 on any finding (`just vocabulary-check`, in `ci`).

`--root DIR` reads the surfaces under another root, so the gate can be shown
to bite on a tree that still carries the words.

Stdlib-only, so a gate that runs on every push cannot break on a dependency of
its own.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent

SURFACES = [
    "paper/sections/*.tex",
    "README.md",
    "CLAUDE.md",
    "doc/rulebook.html",
    "ui/wallet/src/locales/en.json",
    "crates/civitas/personas/paper-brief.md",
    "ui/player/README.md",
]

WORD = re.compile(r"\b(?:un)?seeded\b", re.IGNORECASE)

# The one line allowed to carry the words: the rule that forbids them.
RULE_LINE = "never seeded / unseeded"

LOCALES_DIR = "ui/wallet/src/locales"
LOCALES = ["en", "it", "es", "de", "fr", "zh"]

# Per locale: (concept, word or phrase). A Latin-script entry matches as a
# whole word; a Chinese one as written, where `(?<!...)` keeps a canonical
# compound that contains it (the cover horizon, 覆盖期限) out of the match.
# `row` is the ledger's row, which the wallet calls an account, a contract or
# a corridor by what it is.
RETIRED: dict[str, list[tuple[str, str]]] = {
    "en": [
        ("negative-debt", "balance"), ("negative-debt", "balances"), ("negative-debt", "money"),
        ("negative-debt", "parked"),
        ("part", "stamp"), ("part", "stamps"),
        ("covered", "seeded"), ("covered", "unseeded"),
        ("standing", "backing"), ("standing", "backers"), ("standing", "backer"), ("standing", "unbacked"),
        ("standing", "backs"), ("standing", "backed by"),
        ("stake", "confer"), ("stake", "confers"), ("stake", "conferred"), ("stake", "conferrable"),
        ("seed-member", "guarantor"), ("seed-member", "guarantors"),
        ("free-actions", "allowance"), ("free-actions", "activity budget"),
        ("bond", "operation bond"), ("bond", "headroom"), ("bond", "frees room"),
        ("share", "leg"), ("share", "legs"), ("share", "piece"), ("share", "pieces"),
        ("owed-back", "levy"), ("owed-back", "levied"),
        ("due-date", "maturity"), ("due-date", "maturities"),
        ("term", "arbitration terms"),
        ("day", "epoch"), ("day", "epochs"),
        ("pays-down", "nets"), ("pays-down", "netted"), ("pays-down", "netting"),
        ("pays-down", "repay"), ("pays-down", "repays"), ("pays-down", "repaid"), ("pays-down", "repaying"),
        ("pays-down", "repayment"), ("pays-down", "repayments"),
        ("pays-down", "pay off"), ("pays-down", "pays off"), ("pays-down", "paid off"), ("pays-down", "paying off"),
        ("account", "membership"), ("row", "row"), ("row", "rows"),
        ("corridor", "mirror"), ("corridor", "mirrors"), ("corridor", "watermark"),
        ("guardians", "guardian recovery"),
    ],
    "it": [
        ("standing", "reputazione"), ("standing", "standing"),
        ("standing", "sostenere"), ("standing", "sostiene"), ("standing", "sostengono"),
        ("standing", "sostenuto"), ("standing", "sostenuta"), ("standing", "sostenuti"), ("standing", "sostenevi"),
        ("negative-debt", "saldo"), ("negative-debt", "saldi"), ("negative-debt", "denaro"), ("negative-debt", "soldi"),
        ("seed-member", "garante"), ("seed-member", "garanti"),
        ("free-actions", "franchigia"), ("free-actions", "margine di attività"),
        ("bond", "cauzione operativa"),
        ("term", "durata"), ("term", "durate"), ("term", "termini di arbitrato"),
        ("day", "epoca"), ("day", "epoche"),
        ("account", "appartenenza"), ("row", "riga"), ("row", "righe"),
    ],
    "es": [
        ("standing", "reputación"), ("standing", "standing"),
        ("negative-debt", "saldo"), ("negative-debt", "saldos"), ("negative-debt", "dinero"),
        ("seed-member", "garante"), ("seed-member", "garantes"),
        ("free-actions", "franquicia"), ("free-actions", "margen de actividad"),
        ("bond", "fianza operativa"),
        ("term", "plazo"), ("term", "plazos"), ("term", "términos de arbitraje"),
        ("day", "época"), ("day", "épocas"),
        ("account", "membresía"), ("row", "fila"), ("row", "filas"),
    ],
    "de": [
        ("standing", "Ansehen"), ("standing", "Rückhalt"), ("standing", "standing"), ("standing", "gestützt"),
        ("bond", "gebundene Einsätze"), ("bond", "Betriebskaution"),
        ("negative-debt", "Guthaben"), ("negative-debt", "Geld"),
        ("seed-member", "Bürge"), ("seed-member", "Bürgen"),
        ("free-actions", "Aktivitätskontingent"), ("free-actions", "Aktivitätsguthaben"),
        ("term", "Laufzeit"), ("term", "Laufzeiten"), ("term", "Schlichtungsbedingungen"),
        ("day", "Epoche"), ("day", "Epochen"),
        ("account", "Mitgliedschaft"), ("row", "Zeile"), ("row", "Zeilen"),
    ],
    "fr": [
        ("standing", "assise"), ("standing", "réputation"), ("standing", "standing"),
        ("negative-debt", "solde"), ("negative-debt", "soldes"), ("negative-debt", "argent"),
        ("seed-member", "garant"), ("seed-member", "garants"),
        ("free-actions", "franchise d'activité"), ("free-actions", "quota d'activité"),
        ("bond", "caution d'exploitation"),
        ("term", "terme"), ("term", "termes"), ("term", "clause d'arbitrage"),
        ("day", "époque"), ("day", "époques"),
        ("account", "adhésion"),
    ],
    "zh": [
        ("validator", "验证人"), ("guardians", "守护人"), ("standing", "信用地位"),
        ("standing", "背书人"), ("stake", "可背书"),
        ("negative-debt", "余额"), ("negative-debt", "货币"),
        ("free-actions", "活动额度"), ("free-actions", "操作额度"),
        ("bond", "操作保证金"),
        ("term", "(?<!覆盖)期限"), ("term", "仲裁条款"),
        ("day", "纪元"),
        ("account", "成员资格"), ("account", "成员身份"),
        ("suspended", "暂停"),
    ],
}

# Key -> the concepts its string may name in every locale, and why.
EXEMPT: dict[str, set[str]] = {
    # The glossary names the rulebook's word where the wallet uses another.
    "glossary.part.definition": {"part"},
    "glossary.share.definition": {"share"},
    "glossary.owedBack.definition": {"owed-back"},
    "glossary.day.definition": {"day"},
    # The Network page's own figure is the epoch, and says what one is.
    "network.epoch": {"day"},
    "network.epochHelp": {"day"},
    # Shown only on a chain whose epoch is not a day (`lib/epoch.ts::epochIsDay`).
    "acceptance.maxTermEpochs": {"day"},
    "transactions.maturity": {"day"},
    # "One per line": a line of text, not a ledger row (it riga, de Zeile).
    "settings.connection.nodes": {"row"},
    "transactions.arbiters": {"row"},
}

PLACEHOLDER = re.compile(r"\{[^{}]*\}")


def _pattern(word: str) -> re.Pattern[str]:
    if re.search(r"[\u4e00-\u9fff]", word):
        return re.compile(word)
    return re.compile(r"(?<!\w)" + re.escape(word) + r"(?!\w)", re.IGNORECASE)


def _flatten(tree: dict, prefix: str = "") -> dict[str, str]:
    out: dict[str, str] = {}
    for k, v in tree.items():
        path = f"{prefix}.{k}" if prefix else k
        if isinstance(v, dict):
            out.update(_flatten(v, path))
        elif isinstance(v, str):
            out[path] = v
    return out


def _strip(text: str) -> str:
    while True:
        bare = PLACEHOLDER.sub(" ", text)
        if bare == text:
            return bare
        text = bare


def locale_findings(root: Path) -> tuple[list[str], dict[str, int]]:
    """Every retired word in the six locale files, by file, key and word."""
    out: list[str] = []
    per_file: dict[str, int] = {}
    for name in LOCALES:
        path = root / LOCALES_DIR / f"{name}.json"
        if not path.exists():
            continue
        rel = path.relative_to(root)
        per_file[str(rel)] = 0
        strings = _flatten(json.loads(path.read_text(encoding="utf-8")))
        patterns = [(concept, word, _pattern(word)) for concept, word in RETIRED.get(name, [])]
        for key, text in strings.items():
            bare = _strip(text)
            exempt = EXEMPT.get(key, set())
            for concept, word, pat in patterns:
                if concept in exempt:
                    continue
                for m in pat.finditer(bare):
                    per_file[str(rel)] += 1
                    out.append(f"{rel}: {key}: {m.group(0)!r} (retired for {concept})")
    return out, per_file


def findings(root: Path) -> tuple[list[str], int]:
    out: list[str] = []
    read = 0
    for pattern in SURFACES:
        for path in sorted(root.glob(pattern)):
            read += 1
            for lineno, line in enumerate(path.read_text(encoding="utf-8").splitlines(), start=1):
                if RULE_LINE in line:
                    continue
                for m in WORD.finditer(line):
                    out.append(f"{path.relative_to(root)}:{lineno}: {m.group(0)!r} in: {line.strip()[:100]}")
    return out, read


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="exit 1 on any finding")
    parser.add_argument("--root", type=Path, default=REPO_ROOT, help="read the surfaces under this root")
    args = parser.parse_args(argv)
    root = args.root.resolve()
    found, read = findings(root)
    if read == 0:
        print(f"vocabulary-check: no surface found under {args.root}", file=sys.stderr)
        return 1
    words, per_file = locale_findings(root)
    if len(per_file) != len(LOCALES):
        print(f"vocabulary-check: {len(per_file)} of {len(LOCALES)} locale files found under {args.root}", file=sys.stderr)
        return 1
    for line in found:
        print(f"vocabulary-check: {line}")
    for line in words:
        print(f"vocabulary-check: {line}")
    if not found:
        print(f"vocabulary-check: {read} surface(s) say covered/uncovered and nothing else.")
    for rel, n in per_file.items():
        print(f"vocabulary-check: {rel}: {n} retired word(s)")
    total = len(found) + len(words)
    if total == 0:
        print("vocabulary-check: the six locale files use the wallet's words and nothing else.")
        return 0
    print(f"vocabulary-check: {total} finding(s).", file=sys.stderr)
    return 1 if args.check else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
