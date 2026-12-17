# Security

**Report a vulnerability by email to yango0@protonmail.com**, not in a public
issue or pull request. Say what breaks and for which party, on which component
and commit, and give the steps or the probe that shows it.

## In scope

- `edet-node`: the state machine and its invariants, the block codec and the
  store, the client API and its sealed reads, the corridor service, the
  embedded engine's configuration.
- The wallet (`ui/wallet`) and its clients (`src-tauri`, desktop and Android):
  what it signs, what it believes, what it keeps on the device.
- The protocol as the paper specifies it, where it breaks at an edge.
- The operator's book (`doc/runbook.md`), where following it leaves a node or
  its members exposed.

## Known and deliberate

The costs the paper's security section and `CLAUDE.md` (Watched) name are
chosen. A report on one helps when it shows the cost is larger than stated.
A defect in Malachite or another dependency goes to its maintainers; say here
too if edet is exposed to it.

## Supported versions

The latest release only.

## How a fix ships

A fix that leaves what a committed block means unchanged ships as a release:
operators replace the binary with a release build whose SHA-256 they compare
with the release notes' (`doc/runbook.md`, its opening). A fix that changes it
raises the protocol stamp and is crossed by the coordinated upgrade (section
8).
