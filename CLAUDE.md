# CLAUDE.md

`paper/edet.pdf` is the specification, `README.md` the front door,
`doc/runbook.md` the operator's book, `doc/rulebook.html` the member's. This
file holds the rules a change must keep and the decisions not to re-open; the
mechanism is the paper's and the code's. **A change updates the paper, the
README and every `doc/*` file it makes untrue, in the same commit.**

## The model

**Capacity is the maximum flow into an account from the community's seed
members, across directed stakes of what payers have placed. Nobody can stake
beyond what they may confer. Outstanding credit reserves its flow.** The
medium is debt and negative debt (`crates/state/src/sale/`, `Member.pos`).
**Say negative debt, never money; say covered / uncovered,
never seeded / unseeded** (`vocabulary-check`); the wallet names each concept
with one word (`ui/wallet/src/lib/glossary.ts`), and the gate bans the retired
ones in all six locales. Nor say it is not money: say what it does (it pays
any member and holds its value at the community's risk) and what it is not
(issued, redeemed, interest-bearing). Negative debts plus the reserve
(`State::recovered`) equal what is owed to the community (`invariants`). Do not
re-litigate the model: what breaks is something at an EDGE.

## Verifying

- `just ci` is the gate and the only thing GitHub Actions runs, its four parts
  (`ci-checks`, `ci-engine-1`, `ci-engine-2`, `ci-rest`) a job each; a new gate
  goes in one of them. Read its exit code. About half an hour, longer on a
  loaded box. Run it last, detached. Outside it: `just engine-test-release`, `just soak HOURS`, `just fuzz
  TARGET SECS`, `just props`, `just cost`, `just arm-pins all`, `just latency`,
  `just powercut DIR` (root: `sudo scripts/powercut.sh DIR` first).
- Green is a claim about the gates that EXIST: `paper-constants-check`,
  `paper-figures-check`, `seed-table-check`, `proof-fixture-check`, `tx-digest-check`,
  `attest-fixture-check`, `view-shape-check`, `rulebook-check`,
  `toolchain-check`, `vocabulary-check`, `fuzz-corpus`, `arm-pins` (aarch64
  under qemu, same pins), the client's English against `en.json`,
  `scripts/npm-audit.py`. A kernel `pub const` change runs `just
  paper-constants`; a deliberate behaviour change runs `just swarm-pin` and the
  diff is READ, then `just paper-figures` (about five minutes) and the sentences
  that cite a moved figure are READ.
- **A validator is a RELEASE build** (`just node-release`, overflow checks on,
  built under `nix develop`, its SHA-256 compared). The compiler is
  `rust-toolchain.toml`'s exact version, the one `flake.nix` pins.
- `src-tauri` and `fuzz/` are workspaces of their own. Nothing in `ci` RUNS the
  client: what the WebView, the camera and background mode do is a claim about
  a handset until walked there.
- **A probe is decided by the code, never by the box's speed**: limiters read
  a clock the probe freezes; a harness waits on what the cluster does
  (`common::Patience`): `slow` once a budget of blocks AND seconds is spent,
  `stalled` once nothing moved for `common::HANG`, the one clock that ends a
  wait; a node that exits fails the wait on its port at once. No probe bounds
  a start, a commit or a restart in seconds. A measurement on this box is a
  RATIO, A/B in one sitting.
- Engine harnesses spawn `target/debug/edet-node` and bind FIXED loopback
  ports (each harness names its own): `ss -ltn` first, never build the node
  while one runs, and give a delegated harness build a worktree of its own. A
  build-cache daemon may GC `target/` mid-run.

## Method

- Write the probe that FAILS without the check, then mutate the code to prove
  it bites; restore a mutated file by writing its text back (a moved backup
  keeps an old mtime and cargo links the mutant).
- Measure the sentence a claim rests on, at the quantifier it uses, over time.
- Ask WHICH PARTY and WHICH QUANTITY before believing a reading.
- When you have built a fix, attack it. Silence is not health.

## Rules

- **THE TREE IS A SNAPSHOT, NOT A CHANGELOG**: no dates, hashes, "used to",
  "since" outside git.
- **A gate is a claim about what it CHECKED**: a skip that exits 0 is a lie.
- **A bound shared by every party is a lever for the first party to fill it**:
  bound per party, and bound who counts as one (an IPv6 /48 is one party; a
  read a member signs spends its own bucket, `bill_signed_read`).
- **Determinism**: no `HashMap`/`HashSet`, no wall clock and no `f64` amount
  on the commit path; ordered iteration; AMOUNTS cross the `f64`/integer
  boundary exactly twice (entering `apply`, leaving `serve`); ratios stay
  `f64` under IEEE operations only, transcendentals through `libm`.
- **A zero-priced transition destroys its own precondition.** A bond is
  charged per transaction. A stock is priced by a reservation, a rate by a
  budget.
- **A row only appears beside a write somebody paid for AND that succeeded**:
  `dispatch` has no rollback, so resolve, validate, seat LAST.
- **A seller is paid on cover exactly what the buyer reserves**: the cover is
  read at the release its seller's receipt makes, the reservation is taken
  before any share is paid, and a reservation that finds less is an Error, never
  a row owed to the community that is no leg (`invariants`).
- **The cover index is exact or absent, and today's search is its reference**
  (`flow::index`, `state::cover`). Every write to the stakes, `reserved` or the
  pool goes through their journals, whose index channel it is heard on; a
  write it did not hear (`All`, a closed channel, another reader's token) and a
  relabel past its budget drop it, and an absent or declining index answers
  nobody: today's ball, then its whole search, answer. Under
  `debug_assertions` every guided reading and reservation is held to today's
  on the same maps and panics on a difference, so every suite is the equality
  test; the audit holds the levels to their certificate, at the block's delta
  and whole. A search the index cannot serve (a seed member's own, the
  declared seed's re-take, a pin's) is routed to today's by name.
- **An audit clause never compares a stored fact with a LIVE parameter**, nor
  with what an exit, a withdrawal or a re-denomination moves on its own.
- **One code path, two economic acts**: list every transition that reaches
  the line you changed. When a fix turns a test red, read what it GUARDED.
- **Every discharge is authorised by the party who loses if it is wrong.**
- **A refusal reads nothing its caller may not see**: a crank refuses with one
  code whatever is missing; a signed act asks the signature before it reads
  the signer's own state; a dry run's outcome goes to a validator or a member
  the transaction requires (`views::required_signers`), and a transaction's
  outcome to its signers and the validators (`views::tx_outcome`).
- **Ledger state carries what must be ENFORCED**; capacity is the one
  quantity not kept. When code and paper disagree, find which is coherent.
- **An envelope that authorises nothing never reaches a block**; a block is
  bounded in the form it travels in (`MAX_BLOCK_BYTES`, `MAX_TX_BYTES`).
- **A fail-stop is only as deep as the WAL order**: append after the audit; a
  violated invariant, a panic on a certified block, a certified block refused,
  a store write refused and the engine's safety hang each halt the replica and
  answer every read 503. An `Invalid` verdict is final for this node. A
  proposer runs its batch on an exact copy first and leaves out an envelope
  that trips the audit or panics (`replica::dry_run`, `ET-ING-006`), within
  `DRY_RUN_BUDGET`. It is no stamp: a refused boundary, a proposer without the
  rule and a transition the audit passes still halt the set.
- **Protocol stamps** (`codec::PROTOCOL_VERSION`, 26): bump it with any change
  to what a committed block MEANS, who proposes a round included; every stamp
  is crossed by the coordinated `upgrade`. **A change to the state's SHAPE
  ships its CONVERTER**: freeze the old shape in `shape::s<STAMP>` with
  `into_next`, pin its descriptor off the real build, list it in
  `shape::RETIRED`, raise `codec::STATE_SHAPE_STAMP` (25), `just shape-pin`.
- **A wallet policy is not a standing consent**: the acceptance rule never
  declines a covered purchase on a score (signed at or below `accept`, held
  above), holds an IOU, signs none on a score (`autosign.ts::judgeEntry`); a
  name on the trusted list is signed up to its ceiling on what it owes
  (`lib/policy.ts`), a ceiling the member wrote behind a fresh proof; for a
  buyer in default it signs nothing, holding a covered purchase and a name and
  declining an IOU. An act that outlives the session asks a fresh proof
  (`lib/reauth.ts`).
- **The rule decides one sweep at a time**: nothing in it may hang or drop a
  request in silence; a call that never returns is bounded, and a node that
  times out costs the sweep one deadline.
- **The front door is read before the specification**: a wrong string is a
  promise. The client's origin is part of the wire.
- **The app is self-contained**: no string in it names the rulebook, the paper
  or any document outside it; a word is explained in its glossary.
- **Every authenticated request signs a nonce, the method, the target and the
  body's digest on the wire**, and the node it is for where the wallet knows
  its key.
- **Malachite is circlefin's v0.9.0**: a repin is a read of what changed at the
  edges (the `DumpState` shape among them), and of the consensus WAL's entry
  format, which `export-undecided` reads.
- **The node logs through `say!`**, one write a line.

## Settled: decided, not to be re-opened

- One ledger, one total order; no merge and no split of ledgers.
- **Anything beyond a funded payment crosses ledgers only with full feature
  equivalence**; a corridor carries funded payments only (`ET-COR-002`), a
  corridor row is a member, no foreign quantity enters the cut, the partner's
  set is recorded in state. Domestic until then: the IOU part of a purchase,
  rings, stakes, cover, listings and beneficiaries on another ledger,
  arbitration, the invitation guarantee, governance, guardians. One person,
  one account, on one ledger.
- Live covered credit is one pooled flow; the proposer's lever is WHO, never
  how much; a seed member's own debt and every default are fixed holds.
- Only a negative debt retires a debt; every receipt pays its receiver's debts
  first.
- **Whoever pays stakes**, capped at φ of the payer's conferrable
  (`ParamKey::StakeFraction`); backing is automatic: no transition lowers a
  stake, no per-pair line, no ex-ante cap, no exposure view.
- **Cover is priced by nothing**: no fee, interest or premium; the reserve is
  `State::recovered`. The levy lends to a default's legs, in one order (the
  reserve, seed members, parts past their stamp, everyone), no cap, no floor,
  no time weighting; the seed member pays it back. A covered debt falling due
  unpaid is carried one term, once, in pieces by the holdings past their
  stamp, largest first, none at dust, the hold divided by route and the
  guarantee on every piece (`sale::carry`).
- A suspended member leaves by giving its negative debt to the reserve; an
  active one spends it first (`ET-LIF-003`).
- **A default's room clears as its leg is paid**, a share its balance pays at
  the substitution at once (a leg closed as written); the defaulter's standing
  stays consumed until it pays (`State::lifted`). No lock, timer or write-off
  vote.
- The seed is never raised; `DeclareSeed` only lowers. A row is seated by the
  first bonded trade; a newcomer's first purchase is covered by the inviter, or,
  seated as a seller, by the member that bought from it (one term, up to that
  purchase, the buyer that signed).
- A consensus key is a claimed key with its holder's proof of possession, at
  every genesis, recovery and registration (`possession.rs`).
- Governance: more than two thirds of the seed to change who orders or votes,
  more than a half otherwise, every bar strict; the seed decides its own
  dilution, no member vote; an act carried by silence waits three terms.
- The wallet computes the digest it signs, believes a figure signed by more
  than a third of the power, learns the set from a declared fingerprint, and
  signs a purchase only for a seller the validators named.
- Signed reads are answered sealed to the signer; sealing is a policy of the
  views, and the consensus port is a firewalled boundary.
- TLS is no part of the protocol (what it would protect is signed or sealed;
  the gossip between validators is signed only, so the runbook puts it behind
  the proxy): inbound TLS is the operator's proxy; the node's outbound client
  speaks https (rustls, bundled public roots) to reach a partner behind one.
- The proposer of round 0 is the validator holding slot `height % total`; a
  later round moves to the next validator by position
  (`EdetContext::select_proposer`).
- No rent to seed members, and no first slice of a covered default on its
  seller: a seed member is paid by its own sales, named before the ceremony
  (`doc/runbook.md` step 0); no vote discount but the member's own record;
  suspension is not a franchise act; no genesis presets; no legal or tax line
  in any document; Doze documented and not fought; the tick's battery cost
  and the recovery's quorum stand; no standing recovery control in the
  wallet; no fee on a hub, no route chosen by a hub; `MAX_ROUTE_HOPS` 3, the
  route search two partners deep, fan-out 128; planet scale deferred.

## Watched: deliberate, with a cost

- A guardian threshold seizes a seed member's vote too, so its guardians are
  seed members; a rotation keeps the address and claims the retired key.
- Before a peer identifies itself only the transport's limits bound it
  (upstream offers no close); the firewall is the boundary.
- Upstream's equivocation evidence is discarded at finalization; no slashing.
- A power cut can leave the consensus log's tail as zeros, which Malachite's
  open reads as entries: the validator halts and takes the move-aside
  (`doc/runbook.md` section 4). No trim in edet; `just powercut` stays red on
  it until upstream cuts such a tail.
- SMUI's slider leaves a frame pending past its `destroy()`, and the frame
  throws once the element is gone (`@smui/slider` foundation):
  `EditWallet.test.ts` lets three frames run before each unmount; in the app
  the throw reaches the console only. It reads `disabled` once, at mount:
  `AppSlider` mounts it again when `disabled` changes.
- A third of the power lost for good is re-founded off the chain
  (`genesis recover`); nothing tells a lost third from an unwilling one.
- A credential or a `/p2p/` post that names no node is good once at every
  node of the ledger inside its window: a hop that captures it spends that
  member's read budget there and receives answers it cannot open.
- Corridor costs (calendar days on two clocks, a hub that never learned of a
  mirror, a lapsed record) are in the paper's corridor section.
- The audit refuses an id space past `State::MAX_MEMBER_IDS` before building
  (`invariants::id_space_holds`).

## Easy to forget

- An epoch is a day the chain RAN (`State::pauses`); a halt advances one.
- The ledger's big maps are `edet_chunked::ChunkMap` (sorted chunks behind
  `Arc`, `BTreeMap`'s answers and bytes) and its member and contract rows
  `edet_state::shared::Shared`: a copy shares every chunk and row until a
  block writes one, so a pass over every row writes through `update_where`
  only the rows it changes (`State::begin_block`), or a held copy pays for
  every chunk the pass hands out (`values_mut`, `iter_mut`, `retain`) under
  the node lock.
- `to_minor` clamps at both ends; `MAX_AMOUNT_MINOR` is an ingress bound;
  every sum the audit takes is `u128`.
- `EDET_*` harness overrides are refused by a release build on a real chain.
- An address derives from the chain id and the seating key: one key on two
  ledgers is two accounts; a member id names a row of one ledger.
- `status.json` keeps its last height across a restart: wait for `> tip`.
- `src-tauri/gen/` is generated; ours is tracked by a whitelist.
- The JSON reader is built with `float_roundtrip`: the consensus WAL holds a
  block as JSON.
- The client's CSP names `ipc:` in `connect-src`: without it Tauri's IPC falls
  back to JSON messages on Linux and raw bytes arrive as arrays of numbers.
