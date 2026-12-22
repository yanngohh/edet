#!/usr/bin/env python3
r"""Keep the wallet's attestation, sealed-envelope, viewer-credential and pass fixtures identical to the node's.

`ui/wallet/src/lib/attest.ts` reimplements `crates/node/src/attest.rs` -- the
digest a validator signs about an answer, and the validator-set fingerprint a
wallet anchors on -- so that a wallet checks, itself, which validators vouched
for a figure; `ui/wallet/src/lib/sealed.ts` reimplements
`crates/node/src/serve/sealed.rs`, the envelope a signed read is answered in
and a submission travels in; and `ui/wallet/src/lib/viewer.ts` reimplements
`crates/node/src/serve/auth.rs::viewer_auth_message`, the bytes every signed
read and dry run is signed over, its body's digest among them. Two
implementations of one digest, one envelope or one message drift, and a
wallet that recomputed a different one would believe nothing, read nothing,
or be refused every signed read. So the oracle is GENERATED: this runs `cargo
run -p edet-node --features serve --example attest_fixture` (and again with
`sealed`, with `viewer`, with `recovery`, the digest a seed member signs to
re-found a chain, and with `pass`, the pass `ui/wallet/src/lib/pass.ts`
verifies as `crates/node/src/pass.rs` writes and refuses it) and replaces
(or, with `--check`, diffs) the block between the two banner comments in
`attest.test.ts`, `sealed.test.ts`, `key-proof.test.ts`, `recovery.test.ts`
and `pass.test.ts`.

Stdlib-only, like `tx-digest-fixture.py`.
"""

from __future__ import annotations

import argparse
import difflib
import subprocess
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
TESTS = REPO_ROOT / "ui/wallet/src/lib/__tests__"
# Each file and the arguments its block is emitted with.
TARGETS = [
    (TESTS / "attest.test.ts", []),
    (TESTS / "sealed.test.ts", ["sealed"]),
    (TESTS / "key-proof.test.ts", ["viewer"]),
    (TESTS / "recovery.test.ts", ["recovery"]),
    (TESTS / "pass.test.ts", ["pass"]),
]

BEGIN = "// --------------------------------- fixtures from the Rust implementation ----\n"
END = "// ---------------------------------------------------------------- the pin ----\n"


def emitted(args: list[str]) -> str:
    out = subprocess.run(
        ["cargo", "run", "--quiet", "-p", "edet-node", "--features", "serve", "--example", "attest_fixture", "--", *args],
        cwd=REPO_ROOT,
        capture_output=True,
        text=True,
    )
    if out.returncode != 0:
        sys.stderr.write(out.stderr)
        raise SystemExit(f"attest-fixture: the example failed (exit {out.returncode})")
    return out.stdout.rstrip("\n") + "\n"


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="fail on drift instead of rewriting")
    args = parser.parse_args(argv)

    stale = False
    for test_file, example_args in TARGETS:
        source = test_file.read_text(encoding="utf-8")
        try:
            start = source.index(BEGIN) + len(BEGIN)
            end = source.index(END)
        except ValueError as exc:
            raise SystemExit(f"attest-fixture: banner comments not found in {test_file}: {exc}")
        before, current, after = source[:start], source[start:end], source[end:]
        fresh = "\n" + emitted(example_args) + "\n\n"

        if not args.check:
            test_file.write_text(before + fresh + after, encoding="utf-8")
            print(f"attest-fixture: wrote the fixture block in {test_file}")
            continue
        if current == fresh:
            print(f"attest-fixture: the wallet's pinned vectors in {test_file.name} match the node.")
            continue
        stale = True
        sys.stdout.writelines(
            difflib.unified_diff(
                current.splitlines(keepends=True),
                fresh.splitlines(keepends=True),
                fromfile=f"{test_file.name} (committed)",
                tofile="attest_fixture example (normative)",
            )
        )
    if stale:
        print("\nattest-fixture: the wallet's pinned vectors are stale -- run `just attest-fixture` and commit.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
