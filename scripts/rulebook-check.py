#!/usr/bin/env python3
r"""Gate the member's rulebook against the ledger it describes.

`doc/rulebook.html` is written by hand from the paper and the code, and it is
the page a member reads to learn what each act needs and what refuses it. A
page that names a refusal no path can produce, or a transaction the ledger does
not have, is a documented behaviour that never happens -- the same defect
`crates/state/src/errors.rs` forbids for a code, one layer further out.

What it holds, and nothing more (prose is not gated and cannot be):

  * every refusal code the page names is a live constant in
    `crates/state/src/errors.rs`, so a retired code fails here;
  * every `Tx` variant in `crates/state/src/tx.rs` has a card (a `rule-head`
    whose name leads with it), and every card whose name leads with a
    capitalised word names a `Tx` variant;
  * every single-word identifier the page sets in `<code>` that is spelled
    like a transition (`CamelCase`) is a `Tx` variant, a `ProposalKind` or a
    `ParamKey`, so a transaction the ledger does not run cannot be described;
  * every version the page states is the workspace's.

Two modes, matching `view-shape.py`:
  * default: report (`python3 scripts/rulebook-check.py`).
  * `--check`: exit 1 on any finding (`just rulebook-check`, in `ci`).

Stdlib-only, so a gate that runs on every push cannot break on a dependency of
its own.
"""

from __future__ import annotations

import argparse
import html
import re
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
RULEBOOK = REPO_ROOT / "doc/rulebook.html"
ERRORS_RS = REPO_ROOT / "crates/state/src/errors.rs"
TX_RS = REPO_ROOT / "crates/state/src/tx.rs"
TYPES_RS = REPO_ROOT / "crates/state/src/types.rs"
CARGO_TOML = REPO_ROOT / "Cargo.toml"

CODE = re.compile(r"\bET-[A-Z]{2,3}-\d{3}\b")
CARD_NAME = re.compile(r'<div class="rule-head"><span class="name">([^<]*)</span>')
CODE_SPAN = re.compile(r"<code>([^<]*)</code>")
TRANSITION_LIKE = re.compile(r"^[A-Z][a-z]+(?:[A-Z][a-z]+)*$")
VERSION = re.compile(r"\bedet v(\d+\.\d+\.\d+)\b")


class SourceParseError(Exception):
    pass


def live_codes() -> set[str]:
    """Codes a `pub const` in errors.rs names; a retired code survives only in
    a comment, which this does not read."""
    text = ERRORS_RS.read_text(encoding="utf-8")
    codes = set(re.findall(r'^pub const ET_[A-Z_]+: Code = "(ET-[A-Z]{2,3}-\d{3})";', text, re.M))
    if not codes:
        raise SourceParseError(f"no `pub const ET_…: Code` in {ERRORS_RS}")
    return codes


def enum_variants(path: Path, name: str) -> set[str]:
    """The variants of `pub enum <name>`, read off the lines at its top level."""
    text = path.read_text(encoding="utf-8")
    m = re.search(rf"^pub enum {name} \{{\n(.*?)^\}}", text, re.M | re.S)
    if not m:
        raise SourceParseError(f"no `pub enum {name}` in {path}")
    variants = set(re.findall(r"^    ([A-Z][A-Za-z0-9]*)\s*(?:[{(,]|$)", m.group(1), re.M))
    if not variants:
        raise SourceParseError(f"`pub enum {name}` in {path} has no variants this can read")
    return variants


def workspace_version() -> str:
    text = CARGO_TOML.read_text(encoding="utf-8")
    m = re.search(r'^\[workspace\.package\]\n(?:.*\n)*?version = "([^"]+)"', text, re.M)
    if not m:
        raise SourceParseError(f"no `[workspace.package] version` in {CARGO_TOML}")
    return m.group(1)


def findings() -> tuple[list[str], dict[str, int]]:
    page = RULEBOOK.read_text(encoding="utf-8")
    codes = live_codes()
    tx = enum_variants(TX_RS, "Tx")
    named = tx | enum_variants(TYPES_RS, "ProposalKind") | enum_variants(TYPES_RS, "ParamKey")
    version = workspace_version()
    out: list[str] = []

    cited = sorted(set(CODE.findall(page)))
    for code in cited:
        if code not in codes:
            out.append(f"{code} is named on the page and is no live code in errors.rs")

    cards = [html.unescape(n).strip() for n in CARD_NAME.findall(page)]
    leads = {re.split(r"[^A-Za-z0-9]", n, maxsplit=1)[0] for n in cards}
    for variant in sorted(tx - leads):
        out.append(f"Tx::{variant} has no card (a rule-head whose name leads with it)")
    for card in cards:
        lead = re.split(r"[^A-Za-z0-9]", card, maxsplit=1)[0]
        if lead[:1].isupper() and lead not in tx:
            out.append(f"card '{card}' leads with '{lead}', which is no Tx variant")

    spans = {html.unescape(s).strip() for s in CODE_SPAN.findall(page)}
    for ident in sorted(s for s in spans if TRANSITION_LIKE.match(s)):
        if ident not in named:
            out.append(f"<code>{ident}</code> is no Tx variant, ProposalKind or ParamKey")

    for stated in sorted(set(VERSION.findall(page))):
        if stated != version:
            out.append(f"the page states edet v{stated}; the workspace is {version}")

    counts = {"codes": len(cited), "cards": len(cards), "variants": len(tx), "identifiers": len(spans)}
    return out, counts


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="exit 1 on any finding")
    args = parser.parse_args(argv)
    try:
        found, counts = findings()
    except (SourceParseError, OSError) as exc:
        print(f"rulebook-check: {exc}", file=sys.stderr)
        return 1
    read = (
        f"{counts['codes']} codes, {counts['cards']} cards against {counts['variants']} Tx variants, "
        f"{counts['identifiers']} <code> spans"
    )
    if not found:
        print(f"rulebook-check: {RULEBOOK.relative_to(REPO_ROOT)} agrees with the ledger ({read}).")
        return 0
    for line in found:
        print(f"rulebook-check: {line}")
    print(f"rulebook-check: {len(found)} finding(s) over {read}.", file=sys.stderr)
    return 1 if args.check else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
