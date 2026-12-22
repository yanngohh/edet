# edet v0.8.3

Mutual credit for communities of mutual producers. A member's debt is one
signed number: above zero what it owes, below zero a *negative debt*, what the
community owes the member in kind. A purchase pays its seller at once, in
negative debt the community creates as far as the buyer's capacity covers; what
anybody receives pays their own debts first, so a debt is worked off by selling
to anybody. No fee, no token outside the ledger, no gas, no redemption. What a
member's record earns them is *capacity*, a bounded, non-transferable ceiling
on how much the community will cover them for.

One equation decides admission, reputation, credit limits and Sybil resistance:

> **Capacity is the maximum flow into an account from the community's seed
> members, across directed stakes of what payers have placed. Nobody can stake
> beyond what they may confer. Outstanding credit reserves its flow.**

For a member: **you may owe the community as much as it has put behind you.**

A ledger is one total order over transitions, one state and one validator set,
replicated under BFT consensus by validators the community's institutions
operate, each running one headless node binary. Members run a wallet that signs
locally and reads a node they chose; a handset validates nothing. One ledger
carries as many communities as it likes, since the boundary between two is the
absence of a stake path. Costs are measured on one box from 20,000 to a million
accounts: on one connected ledger a covered trade stays in milliseconds at a
million, and so does a trade past capacity wherever a ball around the buyer
settles its cut or the cover index answers it, which costs seconds there only
where neither does, behind a cut that flips a whole region's reach (Status
gives the figures and the bound); how large one connected community can grow
is an open problem the paper states.

## The model

**There is no membership.** No status, attestation, probation, sponsorship,
admission or creation transition. A row is seated by the first bonded trade that
names its key, priced like every other row; a key that has done nothing is worth
zero. An account's address is bound to its ledger and fixed when the row is
seated: a guardian rotation keeps it, and a key the rotation retires stays the
account's, never seated again and signing nothing but the buyer's side of a
purchase a seller took offline on a pass read before the rotation was asked
for. The same key on another
ledger is another account there.

**A seed member is a member who has declared a seed**: the credit it stands
behind, an accepted liability rather than a rank. A seed bounds the aggregate,
and capacity draws seed only from seed members outside the set being measured,
so a coalition cannot seed itself. A seed covers nothing new while its seed
member owes, and a default's room clears as its leg is paid, so at any moment,
over any number of defaults, a seed member has lost the community at most its
seed. Every seed arc is seated by a ceremony, genesis or an
endorsed amendment, so the roll of seed members is the external seed; a
declaration can only ever be lowered. Governance reads the same figure: assent
weight is a share of the external seed, and a change to who orders the ledger,
to the seed itself, to the visibility of amounts or to a corridor takes more
than two thirds of it (of an amendment, more than two thirds of the seed other
than its author's), anything else more than half; every bar is strict and a tie
fails.
A seed member that leaves levy debt unpaid three terms past its date votes with
what that debt leaves of its seed, and one that signs nothing for twelve terms
votes with nothing until it signs again. An act that carries only because such
votes lapsed waits three terms before it takes effect, and needs the assent of
a seed member that still votes. A governed constant moves only inside its
safe range, and the horizon, the window, the decay, the bond, seat and
stake fractions and the cover window one step an enactment.

**A purchase pays the seller at once.** In one order: the IOUs the seller owes
the buyer net; then the buyer's negative debt, newest first; then cover, as far
as the buyer's capacity carries (made with no node answering, within the
stretch of its count the purchase signs): its debt to the community grows by
exactly the cover, paid to the seller
whole in new negative debt; the rest is an IOU the seller holds, its own risk
and its own consent. What the seller
receives pays the seller's own debts, earliest due first. The negative debts,
with the reserve, always equal what is owed to the community, audited after
every transition, so there is no issuer.

**Only a negative debt retires a debt, and a creditor never has to buy from its
debtor.** An IOU is not negative debt. Whoever a debtor sells to pays its debts
down: a ring of three purchases clears with nobody in default.

**Negative debt keeps its value, and a parked balance bears its share of a
default.** Each part carries an epoch stamped when it is created. A covered
debt still unpaid on its date is carried one more term by the balances held
past their stamp, the largest first, each paying the community a piece as far
as it reaches and owed that piece, the cover divided among the pieces, the
guarantee on each and the debtor's standing still consumed; what nobody reaches
defaults at the date, and a piece unpaid again is credited back to its holder
and defaults. When a debtor the seed covered defaults, the seed members who
stood behind it owe the community their shares as legs, written two terms out;
a leg unpaid when it falls due is lent over the next term, a slice a day, from the reserve, then
from the seed members' balances, then from balances held past their stamp, then
from everyone, each in proportion to what it holds that day, staking nobody. A
balance bears, in proportion and for as long as it is held, the losses the
guarantors have not yet covered, and is given back as they sell. **The reserve belongs to nobody**: it
holds what seed members pay back on lent legs, what is paid to a member that
has left and the negative debt a suspended member gives up as it leaves or a
closed corridor's row holds; it repays the holders by tally. The levy lends and does not forgive:
the leg stays the seed member's own debt, so its allowance is withheld and its
seed covers new credit only beyond what it owes; what the seed member sells
pays it back first, clearing the room the leg held as it pays, and a seed member
nobody buys from gives nothing back. The
term is the community's minimum maturity, chosen at its founding (`genesis init
--term`, 30 if unnamed); how many terms ahead a part is stamped is governed,
one to four. A member leaves in two acts, the second at least 31 epochs after
the first. An active member holding a negative debt cannot leave until it
spends it; a suspended one, which may not spend it, leaves by giving it up to
the reserve.

**Standing is evidence of having owed and paid.** A stake runs from the payer
whose negative debt paid a debtor down to that debtor, capped by a governed
fraction of what the payer may confer, a peak rather than a sum, so a wash loop cannot accumulate. Selling
earns none of it. A seller seats its newcomers on the reach of the members who
owe it instead.

**Within capacity a purchase is covered**: it reserves flow along the path it used, and on default the seed
members whose seed carried it step in and hold the defaulter's debt. Beyond
capacity a seller may still sell on an IOU, which reserves nothing and the
seller bears alone; one purchase carries both, and payments release the cover
first. A newcomer joins most simply by selling to a
member, which pays it as any seller is paid, from its negative debt and then its
cover, so the newcomer holds an IOU only for the rest, and the row takes a seat
of the member's reach; and that member stands behind the newcomer's first
purchase, from anybody, for one term and up to what it paid, covered on its
standing where the newcomer has none of its own. Its other door is its first
purchase, covered by the member that invites it. What either newcomer leaves
unpaid is that member's loss, owed two terms after the default, so a member
should stand behind no more than two terms of its own sales, which the wallet
shows beside the guarantee.

**A purchase is still made with no node answering.** A validator signs the
buyer a pass a seller checks offline, which the ledger never reads; the
purchase names no panel, and signs a stretch of its buyer's count, the running
total of the cover it has promised offline. The count orders a member's
offline promises among themselves: such a purchase draws no more cover than
its stretch leaves free, nor any the buyer's earlier offline promises not yet
ordered may still need, so the seller promised first keeps the cover whichever
purchase reaches the ledger first. It is covered only inside a cover window,
seven epochs from its pass at genesis and governed; past it, it is booked as an
IOU with no cover, and what its pass promised is released with no act by
anyone. A purchase made with a node answering signs no count and draws cover
first come, as between members: a buyer, or its own other device, may spend
online the cover an offline seller expected, and that seller holds an IOU.
Nobody is sanctioned for it, nor for two overlapping stretches, so a wallet
restored from its phrase needs no wait; suspension is the community's vote
alone.

**The seed's cover has a term.** A purchase is covered only at a term inside
the cover horizon, a year at genesis and governed; past it, it is an IOU. A debt
to the community is never extended, nor a carried one; an IOU is, by both
parties, while neither has left.

**Support is directed proceeds.** A supporter lists beneficiaries with a share
each of what its sales bring in, paid after its own debts due within a third of
the term. A share pays down what the beneficiary owes and never more.

**Rings of defaulted IOUs net themselves** at the epoch sweep, by their
minimum, with no signature, staking nobody.

**A community is a region of the stake graph.** Nothing in the state names one.

**Between ledgers there is a corridor, and what crosses is a member.** A
corridor to a partner ledger is one ordinary row on this one, opened by a vote
at more than two thirds of the seed: no key, no seed, no guardian, never retired,
operated by this ledger's own validators, so no foreign state root authorises a
transition and no foreign quantity enters the cut. The state records the
partner's validators' consensus keys and counts a partner's answer as evidence
when keys holding more than a third of that power signed it, for 90 epochs from
the epoch it recorded the set or last read it again and no longer: the node
reads it again, the same set at a higher partner height, when the record is
half that old, and a set that outran the record is followed by the vote that
repoints the corridor. **A corridor
carries funded payments only**: a member pays across by a send, funded or
refused whole, so what its negative debt and cover do not pay does not cross,
and credit stays between members of one ledger. The beneficiary signs the
mirror on the other ledger, where the corridor row buys from it at the
corridor's rate, priced as a sale; if it does not within three calendar days,
anybody records a refusal and the sender is refunded. The receiving ledger
handles each number once, in any order, inside a window of 1,024 numbers, on
the evidence of one attested page of the sending ledger's line; a refusal and a
settlement each take a page of numbers at a time. A member may leave two sends
waiting more than a calendar day on a corridor. A send nobody settles within
365 calendar days is lost to its sender. **A payment may name a route** of up
to three ledgers past the partner: a hub forwards it unsigned, its row for the
ledger the payment came from buying from its row for the next, funded only; the
outcome walks back, so an onward send refused, or lost on the hub, refunds the
sender. A hub forwards only where a vote above half the seed turned that
corridor's forwarding dial on, its seed stands behind what it carries exactly
as far as its members have staked its row, and it is paid nothing for it. The
sender's wallet finds the route and shows the rates its node last saw as
estimates. The record of a send is its purchase's own row, and each corridor is
one leaf of the state root. The rate is one to one at the opening and a
governed price after it, within a factor of two a vote; a re-denomination on
either side moves it so that no real price changes. A corridor closes with its
sends in flight lost and every debt the row owes due at the close. A coalition
spanning ledgers draws at most the sum of each ledger's cut into its part. The
route search asks a partner's own search when none of the partners forwards to
the destination, at most two partners deep. Not built: a route a hub chooses, a
fee (there is none, ever), a merge.

`paper/edet.pdf` is the specification. `CLAUDE.md` carries the rules a change
keeps and the decisions not to re-open.

## Why it is Sybil-proof

> **The free-signature bound.** Every ledger event is a signature, and
> signatures are free. No quantity computed from ledger events alone can be a
> seed: the seed must be a commitment by somebody with something to lose outside
> the ledger.

Capacity is a cut, so the bound applies to any coalition as a whole: splitting
across identities gains nothing, since stakes internal to a set never cross its
boundary. Nothing is detected and no heuristic is tuned. Every row is a probe
against an independent max-flow oracle, gated (`sim/suites/security.py`):

| claim | measured |
|---|---|
| minting identities confers nothing | a fresh key has no incident stakes, and a seed is seated only by a ceremony |
| wash trading confers nothing | 2000 purchase-and-repayment cycles between accounts nobody backs → capacity **0** |
| an IOU retires nothing | a key with no negative debt and no cover buys from a member who owes → an IOU in full, no stake |
| one seed is lent once | one seed member of 2500 backing k = 2, 5, 20, 100 debtors → **2500** in total |
| a malicious seed member is bounded | 20 sybils, 50 rounds, with back-staking → **2500**; a seed member curing its own defaulter loses its seed once over four rounds |
| a coalition cannot seed itself | 8 rounds of self-appointment → pinned at external backing |
| nor cover the accounts it backs | 12 joiners, 12 sybils, a seed of 100 → **100** seedable |
| no double-draw across sellers | 50 sellers selling to one buyer on its cover → the total equals the cut |
| usage cannot be a seed | 1000 paid trades, no seed members → no stake written, cut **0** |
| attacking costs what participating costs | capacity extracted is linear in real backing, at **1.00×**, for the write surface too |
| a row is a stock priced in the cut | a seat holds one seat unit of the sponsor's reach: **50** rows behind one edge of 500.00, **500** behind 5,000.00; a community seats its seed over the unit and then nobody |

What is assumed is that seed members can bear what they declared: the protocol
enforces the consequences and cannot verify the promise. Every statement is
scoped to one ledger; across ledgers a corridor is a member of each, and the
bound composes as the sum of the ledgers' cuts.

Capacity is consensus-critical: integer Dinic over minor units, ordered
iteration, no floating point in the path. A committed block is re-audited over
the whole set family without computing a cut: a covered obligation stores the
flow it drew, which the audit verifies as a witness. A query builds only the
accounts that can reach the one it asks about and answers exactly what the
whole build answers (`just cost`).

## Layout

| Path | Contents |
|---|---|
| `paper/` | **The specification**: model, security argument, genesis and seed-sizing guidance, implementation, verification. LaTeX and the built PDF; constants generated from the kernel, swarm figures from the swarm commands |
| `crates/kernel` | The deterministic economic kernel: integer max-flow capacity, reservation and release, decay, the advisory risk score, the genesis constants. Pure functions |
| `crates/state` | The state machine: twenty-four transitions, the medium, the reserve and the levy, six invariants audited after every committed block and a seventh, determinism, held by the state root, named error codes, the Merkle state root with inclusion proofs. Engine-agnostic: `apply(state, tx, signers, time)` |
| `crates/node` | Blocks and their codec, the durable store (WAL + snapshots), the mempool, deterministic replicas; the client HTTP API and sealed per-viewer reads behind `--features serve`; the corridor service (`src/corridor/`) and the route view; the embedded Malachite engine behind `--features malachite` |
| `ui/wallet` | Svelte + SMUI wallet (purchases, support, governance, requests, the network's status, on a Linux desktop the node run on that computer, onboarding, one word per concept in an alphabetical, searchable glossary; i18n ×6; BIP39 phrase and encrypted vault). It computes the digest it signs, believes a figure only when validators holding more than a third of the power signed it, and refuses to sign without a declared chain id. The acceptance rule signs while the app runs, in front or in background mode |
| `src-tauri/` | Tauri v2 desktop and mobile client: a signing wallet, not a validator. On a Linux desktop it watches a node run there as a systemd service, and starts and stops that service (`node_host.rs`): the node stays a program of its own, and the client links none of it. The Rust half holds the vault's device key in the OS keychain (Android Keystore), asks the screen lock before an act that outlives the session, and keeps the WebView alive when the member looks elsewhere (a tray on the desktop, a foreground service and a re-resumed WebView on Android, `edet-background`) |
| `crates/swarm` | **The strategy swarm**: archetypes over the real transition function, judged by the real audit after every transition; `corpus.json` pins the scenes. The state suite's fixtures and the node's block replay run through it, and so does the adversarial generator of the commit path, which the state fuzz draws from a seed and `fuzz/` from a fuzzer's bytes |
| `crates/civitas` | **A community of model-driven people** over the same transition function: one model session per person, seeing only what a wallet sees. A run writes a tape that `replay` re-derives with no model call. Run by hand, never by `ci` |
| `ui/player` | Svelte reader for an indexed civitas run |
| `sim/` | An independent max-flow oracle in numpy/scipy, the security probes, the kernel cross-pin fixtures |
| `CLAUDE.md` | The rules a change keeps and the decisions not to re-open |
| `SECURITY.md` | Where to report a vulnerability, and how a fix ships |

## Build

```sh
just ci                         # every gate, in order; the authoritative list
cargo nextest run --workspace   # kernel + state machine + replication + node
python3 sim/run.py --fixtures   # the security probes + kernel cross-pin freshness
just swarm                      # the pinned agent-population corpus (in ci)
just arm-pins                   # the kernel suite and the swarm corpus on aarch64 under qemu, held to the same pins (in ci)
just fuzz <target> [secs]       # one fuzz target under cargo-fuzz; `just props` the kernel's properties at more draws
just cost                       # the cost tables (not a gate: wall-clock)
just swarm-lapse | swarm-support | swarm-municipality | swarm-producer | swarm-carry | swarm-fraction   # out of band
just civitas-run <cfg> <dir>    # a model-driven town; by hand, spends money at a model API
just quadrant-figures <used> <used-thinly> <tried-then-left> <not-used>   # the paper's quadrant bars, read off the four towns' indexes (not a gate: the tapes are not in the repository)
just node-release               # the binary a validator runs (release, overflow checks on), and its SHA-256
cd paper && pdflatex edet.tex   # the paper (twice for cross-references)
just tauri                      # the desktop app (nix develop .#tauri)
just android-apk                # the debug APK, one ABI (default aarch64; nix develop .#android)
just android-install            # install it; refuses an APK older than the sources
just android-run                # build, install, start a node, follow the device log
just dev                        # N local nodes + wallets on the real engine
just engine-test                # the engine's integration tests (real processes, real gossip)
nix develop                     # the reproducible toolchain (Rust 1.100 + python)
```

`just ci` runs `fmt-check · paper-constants-check · paper-figures-check · seed-table-check ·
proof-fixture-check · tx-digest-check · attest-fixture-check · view-shape-check ·
rulebook-check · vocabulary-check · toolchain-check · clippy · test · fuzz-corpus · engine-check ·
engine-test · sim · swarm · arm-pins · ui-check · ui-test · e2e · tauri-deps · tauri-check · audit`, and
GitHub Actions runs the same list and nothing else, as four jobs side by side
(`just ci-checks`, `ci-engine-1`, `ci-engine-2`, `ci-rest`). **Read its exit code** (`set -o
pipefail`). `audit` queries a live advisory registry and fails on any known
vulnerability in the node's, the client's or the fuzzer's lockfile, none
ignored; it exits 2 when a checker could not run.

The signed release APK and AAB are CI's: pushing a `v*.*.*` tag runs
`.github/workflows/android-release.yaml`, which verifies the signature and that
R8 kept both plugin classes. Only the release build is the one to hand a member:
the debug APK is debuggable, so `adb shell run-as` reads its private directory.

## Running a node that is reachable

**A validator runs a release build** (`just node-release`, then
`target/release/edet-node malachite --home DIR ...`) with `overflow-checks` on,
so an arithmetic overflow in a block is a deterministic fail-stop every node
takes at the same height; a proposer runs its batch on a copy of the ledger
first and leaves out an envelope that would panic or break an invariant. Every
other launcher in the justfile is a debug harness. The
compiler is pinned (`rust-toolchain.toml`, the version `flake.nix` provides),
and `just node-release` prints the binary's SHA-256 for the operator to compare
with the release notes' (the runbook says how); the path it was built under
is remapped, so the line does not depend on the operator's directories.

**A validator's clock is a liveness input.** A block may lead or trail a
validator's clock by ten minutes before that validator refuses to vote; a
refusal a quorum overrides is a fail-stop for the refuser, which rejoins by
sync once its clock is right. Keep validators on NTP.

**A halt is a pause.** An idle chain commits an empty block about once a
second, so a calendar day with no block is a halt, not a ledger day: the block
that resumes advances the ledger one epoch and records the days missed, and
every date the ledger keeps moves with it. `/network` serves the halts and the
wallet dates every epoch through them.

**The client API is plain HTTP, and what a member reads and submits travels
sealed.** Every authenticated read signs its own request, admitted once inside
a 60-second window, and its answer comes back sealed to the key that signed it
(X25519 on the member's Ed25519 key, XChaCha20-Poly1305) with the validator's
attestation over the envelope; a body is padded to a power of two over a 512-byte
floor first, so its length says a size class, and an empty queue weighs what a
queue of one request weighs. A submission goes sealed to the consensus key that attested the
wallet's last read there, padded the same way. In the clear stay anonymous reads,
the credential headers and the gossip between validators. So the sealing does
not rest on TLS; the gossip does, and the runbook puts each validator's client
port behind its TLS proxy (or the validators on a private network). The
default bind is loopback. Behind a proxy start the node with
`--trust-forwarded-for` and have the proxy OVERWRITE `X-Forwarded-For`, or
every reader shares one rate-limit bucket; `/p2p/` admits a post only under
the consensus-key signature of a validator of the set the ledger names, and
the proxy keeps everyone else's posts off it. An IPv6 reader is keyed by its
/64, coarsened by `--ipv6-source-prefix` to a /56 or /48, and every anonymous
reader inside a /48 also spends that /48's budget (`--ipv6-coarse-factor`
readers' worth, 32 by default), while a read a member signs spends that
member's own budget. The
client port holds at most 1,024 connections (`--client-max-connections`)
and closes one that sends no request in 10 seconds (on HTTP/1 also between
requests, so a quiet keep-alive connection goes at 10, and the idle bound of 60
only outlasts that when set above it), and answers 408 to a request not finished
in 30 or a body that stops for 10.
Dry runs, cold capacity pages and a member detail's graph searches run under a
node-wide permit (`--dry-run-permits`), and a request past it is answered 429.

**A validator that is down and comes back** rejoins from a peer while its WAL
is inside every peer's prune margin (86,400 blocks by default: about a day on
an idle chain, less on a busy one); below it,
`export-snapshot` on a healthy node and `import-snapshot` here, verified
against the validator set named inside the imported state. One that cannot
take a height the others locked while it was away, and cannot read the polka
behind the value, is carried the value: `export-undecided` beside a validator
that holds it, `adopt-undecided` on the stopped one, which checks the block
against its own ledger and the prevotes against the set that ledger names
(runbook section 10). One whose consensus log failed has the log moved aside by
`log-aside` once validators holding more than a third of the power attest a
head past the height it was deciding, and takes that height by sync (section
4).

**Upgrading a federation.** Every home is stamped with the protocol the build
speaks (this tree speaks protocol 26, served on `/network` as `protocol`), and
a build refuses a home stamped otherwise. The operators agree a height, every
validator restarts with `--halt-at H`, each runs `edet-node malachite upgrade
--home DIR` with the new build, and the set starts again at H+1. That is the
procedure for every stamp. Where a stamp changes the state's shape, `upgrade`
converts the halted home's snapshot: read with the types of the shape that
wrote it, converted, audited and written over, the one it held kept beside it
for the build before; the chain keeps its id, its history and its corridors,
and every validator prints the same commitment at the halt for the operators
to compare. The shape this tree reads is stamp 25's, a change from 20 (a member
keeps its count, the epoch it was suspended in and an exit pending, and a tenth
and an eleventh governed constant, the pass life and the cover window, entered
them), which was a change from 17 (a
seat records who stands behind its row's first purchase), itself a change from
16 (the governed constants are hashed in the ledger leaf of the root, and a
ninth entered them), so a ledger founded under any stamp from 16 to 24 crosses
to 25 by `upgrade`; one founded below 16 is re-founded. A purchase
signed for 24 does not verify under 25, where it carries its offline terms,
none or some: what waits signed across the halt is refused and signed again.
A corridor reads only a partner on its own stamp, so it is down from one side's
move to a stamp until the other's.
`doc/runbook.md` walks it.

**Re-founding a federation that lost a third of its power for good.**
`export-snapshot` on a survivor carries the last snapshot and every certified
block above it; `edet-node genesis recover --from BUNDLE --chain-id NEWID
--validator ...` (each validator's key proved for the new chain, a key the
ledger already holds for the member included) replays it, prints a request code carrying the new set (each
validator's consensus key and power, which the wallet shows with each one's
share and checks against the fingerprint the assent signs), and, given the seed
members' assent codes signed in their wallets, writes a genesis whose state is
that state copied under the new id, a fresh salt and the new set. The bar is
more than two thirds of the live roll at the certified height, or more than half once
the chain has stood still more than three of its terms, a day the recovered
chain's voters hold to by their own clocks: nothing commits before it. Runbook
section 11.

**Founding a validator federation** is four steps:

1. **Every operator** mints a consensus key and proves it for the chain id
   the author fixed: `edet-node malachite keygen --out priv_validator_key.json
   --prove --chain-id ID --member-key MEMBERKEYHEX` (0600, never printed;
   `malachite prove --key FILE` with the same flags proves a key minted
   earlier), and sends the author the printed key and proof hex, separately
   their member key's public half, and the peer id to the operators who will
   list them. The two keys differ on purpose.
2. **The author** writes the genesis: `edet-node genesis init --chain-id ID
   --out genesis.json --validator ADDR:MEMBERKEYHEX:CONSENSUSKEYHEX:POWER:PROOFHEX ...
   --seed-member ADDR:SEED ... [--term EPOCHS]`. It refuses a consensus key
   without its proof of possession for that member on that chain, a published dev key,
   fewer than four powered validators, one validator at a third of the power
   or more (unless `--allow-blocking-power`, which the file records), and a powered validator that is
   not also a seed member at a twentieth of `v_base`; amounts are sealed unless
   `--open-amounts`.
3. **Every operator** writes their home: `edet-node malachite init --home DIR
   --genesis genesis.json --key priv_validator_key.json --listen
   /ip4/0.0.0.0/tcp/26600 --peers /dns4/b.example/tcp/26600/p2p/PEERID,...`.
   It checks every proof the genesis carries, as every start does, and names a
   founding key that carries none; a release build refuses, there and at
   every start, a real chain's file `genesis init` would not have written. It
   prints the roll, each validator's power, the term, the floor and the
   sealing as the file founds them: each founder checks its own line and the
   whole roll against what was agreed, since the file carries no founder's
   signature. It, and every start, also say a top-level key the node does not
   read and a roll that names no seed member. A pair of validators keeps one
   connection, dialed by the lower id.
4. **Run the release build** behind its proxy: `target/release/edet-node
   malachite --home DIR --client-port 7001 --client-peers
   https://v1.example,... --trust-forwarded-for`, each peer behind its own TLS
   proxy or across a private network, since the gossip between validators
   carries every transaction in the clear.

**The consensus port is private to the validator set**, sealed chain or open,
by ceremony: a firewall or private network extended with every `add-peer`. The
node admits the peers its `config.toml` names, but the refusal comes after the
transport handshake, and a connection that completes it and never identifies
itself is not refused at all, so the firewall is the boundary.

**Adding a validator after genesis.** The member registers the consensus key
from their wallet (`SetConsensusKey`, a priced write) with the key's own proof
of possession, which `malachite keygen --prove --chain-id ID --member ADDR`
prints beside the key; a `ValidatorPower` proposal passes at more than two thirds of the
seed; they write their home with `malachite init --member ID`, and every
running validator adds them with `edet-node malachite add-peer`, read at its
next restart. **Rotating a consensus key**: `keygen --out
DIR/config/next_validator_key.json --prove ...`, register its public half and
the proof from the wallet; the node switches at the height the rotation
commits, no restart. A peer named
by DNS is resolved once, at boot; discovery, `/dnsaddr/` and a name in the
listen address are refused.

## Status

Every design question the tree has met is decided and gated. Each crate holds
its own suites; the node's harnesses run real OS processes, TCP gossip and the
wire codec: a federation founded from a non-dev genesis, validators paused,
dropped and dialed back, a locked value carried to a validator that could not
vote for it, a failed consensus log moved aside, an upgrade, a halt across days,
a re-founding, two ledgers joined by a corridor, a three-validator partner with
a liar and a laggard, a flood of sends around silent beneficiaries, and three
ledgers carrying a payment through a hub. Zero clippy warnings. Measured on one box
(`just cost`, the paper's table, a ratio within one sitting), a covered trade on
one connected ledger reads 0.03 ms at 20,000 accounts, 0.10 ms at 100,000,
0.26 ms at 300,000 and 0.95 ms at a million: its search runs on the smallest
ball around the buyer that holds every route the whole search would take, or
on the routes the cover index advertises (every account's level from the seed
members with room, kept exact beside the ledger and checked by the audit), the
pairs a default left are read off the book, never off every account, and the
write gate reads the reach only as far as each threshold asks. A trade past
capacity asks no more than the buyer's cut and reads it on a ball or the index
too: 7.2 ms at a million where the cut is the buyer's own stakes and 2.3 ms
where it lies a stake behind them; 512 such trades among neighbours, whose
covers need the pool rearranged, read 3.2 s at a million, where the whole
search read 84 to 108 s in an earlier sitting. Behind a cut that flips a whole region's reach, a
satellite of a tenth of the ledger hung off it by one stake, a trade on a copy
keeping no index reads 2.0 s at 1.1 million, the index rebuilt and dropped
again, where the whole search read 1.5 s in an earlier sitting. An ordinary block's audit reads
0.82 ms at a million, and the epoch boundary about two seconds, once a day,
most of it the full root (its whole audit 69 ms, 204 ms and 0.76 s at 100,000,
300,000 and a million; the decay and the sweep retiring empty rows 0.53 s,
the sweep reading only the stakes of rows that could retire). A block applies
its trades in order on every validator, so what bounds one connected ledger is
how often its trades ask past capacity behind a cut that deep. Islands that
share no stake read 0.30 ms a covered trade at 300,000 accounts and 1.03 ms at
a million.

**Not production software**: nothing here has held a real obligation. A green
`just ci` is a claim about the gates that exist, and says nothing about the
client, which `ci` never runs.

## What is left

**A testnet with people.** No seed has been sized against actual trade, and no
default carried through to a cure by people rather than models. Size the seed
on peak simultaneous covered credit (`just seed-table`, `just size-seed`), and
found with five seed members or more, none holding a third (`genesis init`
warns). Validators that
are really apart; custody beyond one handset (StrongBox, an OS upgrade, a
restore onto a second phone).

**Open design questions**: trust in seed members (enforced by consequence,
never collected); how large one connected community can grow on one ledger
and the daily boundary that reads all of it; onboarding that follows the
seed's reach; a stake graph whose topology every member reads (an anonymous
caller is served no backers, and still reads the buckets a payment moves).

**Known and bounded**: the seat ceiling binds (a community seats `Σ seed /
seat unit` rows and then nobody until a ceremony); the state root is linear in
the block and inside one epoch a member holding two of its own proofs learns
whether the record next to theirs changed; lists are served in pages of at
most 500 rows and the wallet walks up to eight; the vault's passphrase is
stretched by scrypt at N = 2^15 (a cost every stored vault was derived with,
so it does not move), and the Android Keystore key that wraps the device key
is bound to no user authentication and carries no key attestation.

## License

GPL-3.0-or-later. See `LICENSE`.
