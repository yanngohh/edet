#!/usr/bin/env python3
r"""Gate the compiler against the one the validator binary is built with.

A validator binary is only comparable between operators if every build uses the
same compiler. Three places name it, and they must be one:

  * `rust-toolchain.toml` at the repository root: rustup reads the nearest one
    from the working directory upward, so the workspace, `src-tauri` (outside
    the workspace, inside the tree) and `sim` all build under it;
  * `flake.nix`: the compiler `nix develop` provides, which is the truth an
    operator compares against;
  * the workflows: a toolchain a workflow names by a floating channel is a
    compiler the file does not choose.

What it holds, and nothing more:

  * the file pins an exact `major.minor.patch`, never a channel, and names
    `clippy` and `rustfmt`;
  * every `rust-bin.stable."<version>"` in `flake.nix` is that version;
  * `ci.yaml` names no `toolchain:` of its own (the file chooses) and every
    other workflow's `toolchain:` is that version, never `stable`, `beta` or
    `nightly`;
  * every `cargo install` in a workflow names an exact `--version '=x.y.z'`: a
    tool that floats can raise its minimum compiler past the pin (a `^2` of
    `tauri-cli` did);
  * the parts `ci.yaml` runs, a job each, are the ones the justfile's `ci` is
    made of: a part missing there is a list of gates that never runs on push;
  * the compiler that runs in the repository root and in `src-tauri` is the
    pinned one (`rustc --version`; under `nix develop` that is nix's rustc);
  * `just node-release` prints the binary's SHA-256 and builds with the checkout
    and `CARGO_HOME` remapped to fixed names, `RUSTFLAGS` its own and no rustc
    wrapper, so the hash does not depend on whose machine built it.

Two modes, matching `rulebook-check.py`:
  * default: report.
  * `--check`: exit 1 on any finding (`just toolchain-check`, in `ci`).

Stdlib-only.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
TOOLCHAIN = REPO_ROOT / "rust-toolchain.toml"
FLAKE = REPO_ROOT / "flake.nix"
JUSTFILE = REPO_ROOT / "justfile"
WORKFLOWS = REPO_ROOT / ".github/workflows"
EXACT = re.compile(r"^\d+\.\d+\.\d+$")


def pinned(findings: list[str]) -> str | None:
    if not TOOLCHAIN.is_file():
        findings.append("rust-toolchain.toml is missing: nothing chooses the compiler")
        return None
    text = TOOLCHAIN.read_text()
    m = re.search(r'^\s*channel\s*=\s*"([^"]+)"', text, re.M)
    if not m:
        findings.append("rust-toolchain.toml names no channel")
        return None
    channel = m.group(1)
    if not EXACT.match(channel):
        findings.append(
            f'rust-toolchain.toml channel "{channel}" floats; pin major.minor.patch'
        )
        return None
    comps = re.search(r"^\s*components\s*=\s*\[([^\]]*)\]", text, re.M)
    have = set(re.findall(r'"([^"]+)"', comps.group(1))) if comps else set()
    for need in ("clippy", "rustfmt"):
        if need not in have:
            findings.append(f"rust-toolchain.toml components lack {need}")
    return channel


def flake(channel: str, findings: list[str]) -> None:
    versions = re.findall(r'rust-bin\.stable\."([^"]+)"', FLAKE.read_text())
    if not versions:
        findings.append("flake.nix pins no rust-bin.stable version")
    for v in versions:
        if v != channel:
            findings.append(f"flake.nix pins Rust {v}, rust-toolchain.toml {channel}")


def workflows(channel: str | None, findings: list[str]) -> None:
    for wf in sorted(WORKFLOWS.glob("*.y*ml")):
        text = wf.read_text()
        for n, line in enumerate(text.splitlines(), 1):
            m = re.match(r"^\s*toolchain:\s*(\S+)", line)
            if not m:
                continue
            if wf.name == "ci.yaml":
                findings.append(
                    f"{wf.name}:{n} names toolchain {m.group(1)}: rust-toolchain.toml chooses"
                )
            elif m.group(1) != channel:
                findings.append(
                    f"{wf.name}:{n} names toolchain {m.group(1)}, rust-toolchain.toml {channel}"
                )


INSTALL = re.compile(r"cargo install\s+(\S+)(.*)")
EXACT_VERSION = re.compile(r"--version\s+['\"]?=\d+\.\d+\.\d+['\"]?(\s|$)")


def installs(findings: list[str]) -> None:
    for wf in sorted(WORKFLOWS.glob("*.y*ml")):
        for n, line in enumerate(wf.read_text().splitlines(), 1):
            if line.lstrip().startswith("#"):
                continue
            m = INSTALL.search(line)
            if m and not EXACT_VERSION.search(m.group(2)):
                findings.append(
                    f"{wf.name}:{n} installs {m.group(1)} without an exact --version '=x.y.z'"
                )


def parts(findings: list[str]) -> None:
    ci = re.search(r"^ci:(.*)$", JUSTFILE.read_text(), re.M)
    matrix = re.search(r"^\s*part:\s*\[([^\]]*)\]", (WORKFLOWS / "ci.yaml").read_text(), re.M)
    want = ci.group(1).split() if ci else []
    have = [p.strip() for p in matrix.group(1).split(",")] if matrix else []
    if not want or sorted(want) != sorted(have):
        findings.append(f"ci.yaml runs the parts {have}, the justfile's ci is {want}")


def active(channel: str, findings: list[str]) -> None:
    for rel in (".", "src-tauri"):
        cwd = REPO_ROOT / rel
        try:
            out = subprocess.run(
                ["rustc", "--version"], cwd=cwd, capture_output=True, text=True, timeout=600
            )
        except (OSError, subprocess.TimeoutExpired) as e:
            findings.append(f"rustc --version in {rel} did not run: {e}")
            continue
        got = out.stdout.split()[1] if out.returncode == 0 and out.stdout.split() else None
        if got != channel:
            findings.append(
                f"rustc in {rel} is {got or out.stderr.strip()!r}, the pin is {channel}"
            )


def release(findings: list[str]) -> None:
    text = JUSTFILE.read_text()
    m = re.search(r"^node-release:\n((?:[ \t]+.*\n?)+)", text, re.M)
    body = m.group(1) if m else ""
    if "cargo build --release -p edet-node --features malachite --locked" not in body:
        findings.append("justfile node-release does not build the release binary")
    if "sha256sum target/release/edet-node" not in body:
        findings.append("justfile node-release does not print the binary's SHA-256")
    for need, why in (
        ("--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=", "remap CARGO_HOME"),
        ("--remap-path-prefix=$root=", "remap the checkout"),
        ('export CARGO_TARGET_DIR="$root/target"', "pin the target directory to the checkout"),
        ("export RUSTC_WRAPPER=\n", "unset the rustc wrapper"),
        ("export RUSTFLAGS=", "own RUSTFLAGS"),
    ):
        if need not in body:
            findings.append(f"justfile node-release does not {why}: the hash would follow the machine")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--check", action="store_true")
    args = ap.parse_args()
    findings: list[str] = []
    channel = pinned(findings)
    if channel:
        flake(channel, findings)
        active(channel, findings)
    workflows(channel, findings)
    installs(findings)
    parts(findings)
    release(findings)
    for f in findings:
        print(f"toolchain-check: {f}")
    if not findings:
        print(f"toolchain-check: one compiler, {channel}")
    return 1 if findings and args.check else 0


if __name__ == "__main__":
    sys.exit(main())
