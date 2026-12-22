# Validator runbook

`DIR` is the home, `LOG` its output, `BIN` the release binary (`just
node-release`; other launchers are debug harnesses). A home holds `config/`,
`edet-store/` (blocks, certificates, snapshot, the `protocol` stamp, the
`LOCK` a running node holds), `wal/consensus.wal` and `status.json`.

**The binary is checked, not trusted.** `just node-release` builds `BIN` and
prints its SHA-256. Every operator builds under `nix develop`, which provides
the one compiler the tree pins (`rust-toolchain.toml` and `flake.nix` name the
same version, `just toolchain-check`), and compares that line with the one the
release notes carry: the release notes carry the binary hash. The recipe
remaps the checkout and `CARGO_HOME` to fixed names, owns its `RUSTFLAGS` and
runs no rustc wrapper, so the hash does not follow the machine, the home
directory or the checkout path; the compiler and the linker do, which is why
the comparison is made under `nix develop`. A line that differs is a binary that
is not the release; do not found or upgrade on it.

## 1. Founding and first start

0. Before any key is made, the founders name the seed members, and each signs
   its declaration: an institution the members buy from (a wholesaler, a
   cooperative that sells to them, a municipality that takes the unit in
   fees), with what it sold to them over the last term, from its own books.
   If none signs, stop: without a seed the ledger is an IOU book. From the
   same books take its margin on those sales (m) and the share of the trade
   credit it gives them that it lost (d); what it sold them in a term over
   the seed it declares bounds from above the share of covered credit that
   comes back to it as sales (s). Where m times that bound is below d, its
   own sales cannot pay for the losses it would bear (the paper's "Which
   communities use it"): declare less, or find a seed member they buy more
   from. Write down too, before the first block, five readings, each
   near-fatal for the covered tier if it holds; the first four are taken at
   three terms, the levy's at six:
   - the share of purchase volume at booking that is not an IOU, purchases
     paid from negative debt counted, under a quarter (`/contracts`);
   - less than half of the negative debt received in the first two terms
     spent within a term of its receipt (each holder's negative debt day by
     day, `/members`);
   - purchases the community covers whole signed at least 15 points less
     often after the first default shows on `/network` than before it, and
     falling at least 10 points more than purchases paid wholly from the
     buyer's negative debt over the same days, which no default touches: the
     control for everything else that changes with time (asked of the
     members: a declined request never reaches the ledger);
   - half or more of the debtors whose purchase defaulted had sold to
     members for cash, in its term, at least what they owed by its date: a
     sale recorded here pays its seller's debts, earliest due first, so they
     could have paid and did not (asked of the members);
   - less than half of what the levy lent holders through the fifth term
     paid back within a term of the loan (each holder's `levied`, day by day,
     `/member/:id`).
   A validator's signed read is served every figure exact.
   Agree too how each seed member opens its line, because a seed stands
   behind nobody until its member has put it there. A seed member's stake on
   a member is written in four ways only: it stands behind a newcomer's
   first purchase, by inviting it or by buying from it; the member repays it
   a debt recorded here, which the seed member signs; the seed member buys
   from a member that owes; or the seed member lists it as a beneficiary and
   its sales pay down what the member owes the community. A seed member that
   seats nobody and only sells for cash writes no stake, and the community's cover stays near
   nothing however large the seed. So each seed member names the customers
   it will sell to on IOU in the first term, for sums near what it means to
   stand behind each (a stake is at most half its seed), and takes their
   repayment on the ledger. Read it at one term: what a member that declared
   no seed can buy on cover, as its wallet shows it.
   A seed member's own debt counts against its own seed: what it owes, its
   purchases on IOU included, is room no member can draw on cover until it
   is paid. Declare the seed over what the seed member will stand behind
   plus the most it will itself owe within a term, or have it pay for its
   own purchases from the negative debt its sales bring it.
   Agree the term (`--term`, step 2) against the members' cash cycle, since
   nothing changes it later: a part of negative debt is past its stamp
   `FadeTerms` terms after it was created (three at genesis, governed from
   one to four: 90 epochs at the term of 30), whoever holds it by then. Held
   past its stamp, a balance is lent to a default's legs before any younger
   one but a seed member's, after the reserve, and pays for a covered debt
   falling due unpaid, its holder holding that debt for a term in its place.
   So a member paid once in a cycle longer than that window, a grower after
   the harvest, holds what it has not spent by then past its stamp.
1. The author fixes the chain id: at most 64 characters, none a space or a
   control character, the id a wallet can declare (`genesis init` and `genesis
   recover` refuse another by name). Each operator runs `BIN malachite keygen
   --out priv_validator_key.json --prove --chain-id ID --member-key
   MEMBERKEYHEX` (its own member key's public half), sends the author the key
   hex, the proof hex and its member key's public half, and the peer id to the
   others. A key minted before the chain id was fixed is proved with `BIN
   malachite prove --key priv_validator_key.json --chain-id ID --member-key
   MEMBERKEYHEX`. The proof is the key's own signature for this member on this
   chain: without it a genesis could name a key its holder never gave, or gave
   for another member.
2. The author runs `BIN genesis init --chain-id ID --out genesis.json
   --validator ADDR:MEMBERKEYHEX:CONSENSUSKEYHEX:POWER:PROOFHEX ...
   --seed-member ADDR:SEED ... [--term EPOCHS]`, hands `genesis.json` to each
   operator privately, over the channel the keys and proofs came by, and
   publishes only its `sha256sum` and the set fingerprint: the file carries
   the state-root salt, which keeps the records beside a proved one from being
   read off its proof, so it is kept as the backups keep it, encrypted and
   offline (`genesis init` says so). A consensus key with no proof is refused
   (`a consensus key with no proof of possession`, naming the command that
   makes one), and so is a proof made for another chain, member or key (`does
   not prove it`). A third of the power or more in one validator is refused
   (`validator N holds P of the T voting power, a third or more`) unless
   `--allow-blocking-power`, which the file then records
   (`allow_blocking_power`). A seed member declaring half of the seed or more
   is warned on standard error, never refused: past half it enacts every
   half-class act alone, and every bar is strict, so exactly half enacts
   nothing.
3. Each checks `sha256sum genesis.json` and runs `BIN malachite init --home
   DIR --genesis genesis.json --key priv_validator_key.json --listen
   /ip4/0.0.0.0/tcp/26600 --peers /dns4/b.example/tcp/26600/p2p/PEERID,...`.
   It loads the genesis as a start does, every proof the file carries checked,
   and names any founding entry whose key carries none (`no proof of
   possession (entries ...)`): ask the author for the file it wrote. Every
   start checks the proofs again; a genesis written before they were asked
   carries none and stays bootable. A release build refuses, at `init` and at
   every start, a real chain's file `genesis init` would not have written:
   fewer than four validators with power, a `min_validators` below four, a
   validator at a third of the power the file does not record, a founding
   validator without the seed floor. `init` then prints the roll as the file
   founds it, as `genesis init` did: every seed member with its address, its
   seed and its share of the roll, every validator with its power and share,
   the term, the validator floor and the sealing. **Each founder checks its
   own line and the whole roll against what step 0 agreed, and stops on any
   line nobody agreed**: the file carries no founder's signature, so a roll
   the author changed after step 0 is caught here or nowhere. `init` and
   every start also say, on standard error and never as a refusal, a
   top-level key the node does not read (a misspelt `seed_members` is read as
   absent) and a roll that names no seed member, which founds a community
   that seeds nothing for good.
4. Each opens the consensus port to the validator set alone (the firewall
   paragraph below, sealed chain or open), puts its client port behind its
   TLS proxy (below), then starts the node:

```sh
BIN malachite --home DIR --client-port 7001 \
  --client-peers https://v1.example,https://v2.example,https://v3.example \
  --trust-forwarded-for >> LOG 2>&1
```

`--client-peers` names the other validators' client URLs, each behind that
operator's TLS proxy (`https://`), or plain `http://` only across a private
network the validators alone reach: **the gossip carries every transaction in
the clear** (a purchase's amount, its parties and their keys, and every draft
of the pending pool), signed by the sender's consensus key and not sealed, so
a member's sealing of what it submits covers one hop and the proxy covers the
rest. List the others only: a node knows its own entry only by its own client
port, which an `https://` URL through a proxy does not carry. A node signs each
post to their `/p2p/` with the consensus key the ledger names for it, bound to
the key that peer's attested `/head` names, and admits a post only from a key
of the set its own ledger names, signed within 60 seconds of its clock, once;
no address and no secret admits one, and a refusal names its reason
(`x-edet-p2p-refused: p2p-...`). A node the set does not name (a follower)
posts nothing there and relays what its clients submit to their `/tx` and
`/pending` routes (`gossip: the validator set names no consensus key this node
holds`). A start naming `--cluster-token` is refused. The client port listens on
IPv4 only (`0.0.0.0` with `--bind-all`, else `127.0.0.1`), so a peer is its
IPv4 literal or the A records of its name; a bracketed IPv6 literal names an
address no connection reaches the port from.

Check: `validator N votes with consensus key HEX (power P at height H)` names
this member (`peer ... dials this node and is not dialed` is the lower-id
rule); `ss -ltnp | grep edet-node` shows 26600 and `127.0.0.1:7001`;
`timedatectl show -p NTPSynchronized --value` answers `yes`; `stat -c %a
DIR/config/priv_validator_key.json` answers `600` (another mode refuses the
boot, `... the consensus key is readable by other accounts on this host`:
rotate the key, section 7, then `chmod 600`; once backed up, delete the copy
`keygen` wrote). `refusing to start: EDET_... is set in this validator's
environment` is a harness override a release build refuses on a real chain:
unset it (the margin is `--prune-margin-blocks`).

**TLS proxy**: it carries the gossip between validators, which travels in the
clear without it (a private network the validators alone reach does the same),
hides from a reader of the wire what else travels in the clear (anonymous
reads, the credential headers), and gives the read budget each reader's
address; a member's sealed reads and submissions do not rest on it. Only it
reaches 7001, and it overwrites the forwarded header:

```nginx
# http context
limit_conn_zone $binary_remote_addr zone=edet_conn:10m;

# server context
client_header_timeout 10s;
client_body_timeout   10s;
send_timeout          30s;
location / {
    limit_conn edet_conn 32;   # one address, however many sockets it opens
    proxy_pass http://127.0.0.1:7001;
    proxy_set_header X-Forwarded-For $remote_addr;   # overwrite, never append
}
location /p2p/ {
    allow 203.0.113.10;   # each peer validator's address: the node admits by
    deny all;             # signature, and this keeps everyone else's posts off
    proxy_pass http://127.0.0.1:7001;
    proxy_set_header X-Forwarded-For $remote_addr;
}
```

**The client port bounds its own connections**, proxy or none. The node holds at
most `--client-max-connections` (default 1024) at once, the rest waiting in
the kernel's backlog for a place, and at most `--client-max-per-source`
(default 32, at most the cap) from one source, keyed as its read budget is
(an IPv4 address, an IPv6 /N, and each /48 at the coarse factor times that):
a connection past its source's share is closed as it is accepted, and the log
says `client listener: N connection(s) closed as they were accepted` at each
power of two. A loopback source is not counted, being the host or a proxy on
it: behind a proxy its `limit_conn` is what bounds an address. A connection that has begun no request in
`--client-header-timeout` seconds (10) is closed, and so is one that carried a
request and stays quiet for `--client-idle-timeout` (60) seconds; on HTTP/1 the
header timeout also runs between requests, so a quiet connection goes at the
smaller of the two and `--client-idle-timeout` matters only set above the
header timeout. A request not answered
in `--client-request-timeout` (30) answers 408 and so does a body that stops
arriving for `--client-body-timeout` (10). Each is a whole number of seconds
from 1 to 3600. The proxy's `limit_conn` should stay well under the cap. **The
node sums the descriptors it may hold** at boot (the client cap, the consensus
transport's places, 800 at upstream's defaults, and 256 beside for the store
and the clients) and raises its soft limit toward the hard one, printing
`descriptor limit raised from S to R`; a hard limit under the sum refuses the
boot naming `LimitNOFILE`, which the service's unit sets (65536, section 2): a
process out of descriptors halts at its next append (sections 4, 5).

`--trust-forwarded-for` only behind such a proxy, nothing else reaching the
port; never `--bind-all` behind one. `--ipv6-source-prefix N` keys an IPv6
reader's rate-limit budget on its /N (default 64, accepted 48–64; coarser when a
hosting range hands out /48s), and every /N inside one /48 also spends that
/48's budget, `--ipv6-coarse-factor F` times one reader's (default 32, about
170 wallets of keys with no account yet polling at once, which read unsigned;
accepted 2–256); a read a member signs spends that member's own budget
instead, whichever address it comes from, and its devices share it (a wallet
polling in the foreground spends about 4 tokens a second of it, reading the
ledger's views only where `/network`'s `moved_at` moved); an IPv4-mapped
address spends its IPv4's.
`--dry-run-permits N` bounds how many dry runs (`/tx/check`), cold capacity
pages, passes whose cut is not cached and member details whose cut or
operation-bond figures are not yet kept for the current ledger the node
computes at once, whoever asks (default half the cores, at least 1); a request
that finds none free for 200 ms is answered 429 with `Retry-After: 1`, and
`/health` is never asked for one.

**Consensus-port firewall**, on every chain: the node closes the connection of
a peer id its `config.toml` does not name once that peer identifies itself, and
answers nothing it asks before then: its sync requests and messages are dropped
by the peer id its handshake proved, so no decided block reaches it. What the
node gossips out is not held back from it, and until it identifies, or for good
if it never does, it keeps its connection. A peer that opens connections and
says nothing holds the port's places, which are all the node has to give. It keeps upstream's transport places (four
times fifty pending and as many established inbound), admits
five connections from one address (`max_connections_per_ip`, which must cover
the validators that share an address: a boot `WARN: N of the peers listed in
config.toml are at ADDRESS` says when it does not), and closes one that has
not finished the handshake after ten seconds. It has no way to close one that
finished it and withholds its identity: the pinned Malachite offers the
application no close before identify, so that connection ends when its peer
leaves or the transport's idle timeout (fifteen minutes) closes it. Enough
addresses fill the places (forty, five each), and the highest-id
validator, dialed by every other, is the one they starve. The port therefore
admits the validators' addresses alone, each the address its connections
arrive from (section 15):

```sh
ufw allow proto tcp from 203.0.113.10 to any port 26600   # once per validator
ufw deny 26600/tcp
```

One let through is named by each validator it reaches: `WARN: peer PEERID
reached the consensus port and is neither a validator the ledger names nor a
configured peer`; more established inbound connections than the set holds, for
thirty seconds, is `WARN: N established inbound connections`: the firewall is
open to somebody. A new validator is allowed before its `add-peer` restart
(section 9), and until that restart the node refuses it and says so: `WARN:
validator peer PEERID was refused at the consensus port`. A rotated key keeps
its rule; a moved address is replaced, rule and peer entry, on every
validator, one restart at a time; a removed one's rule goes.

**What the set survives.** A commit needs more than two thirds of the power.
Four equal validators survive one down and stop at two, unrepairable on chain:
the set changes only by a block the old set commits, and the floor is four
(`ET-VAL-002`); a third gone for good is section 11. Seven survive two. One at a third is that halt alone, so
`genesis init` refuses it unless the file records the choice, and so does
every start of a release build. A validator that is down costs the chain one round
at each height it would have proposed, and one more for each down validator
that follows it in a row in the order (power descending, address ascending),
because a later round names the next validator whatever its power. A stopped chain is paused, not aged: a calendar
day with no block is not counted, so the block that resumes opens the ledger
day after the last, nothing falls due for the days it stood, and `/network`
serves the halt (`pauses`) for wallets to date by.

## 2. Daily health

- `cat DIR/status.json`: `height` moves (a block a second idle), one
  `state_hash` per height, and `chain_id` names the chain; the node rewrites
  it after every commit, so its modification time is the last block's on
  this host's clock; `curl -s https://node.example.org/head` from
  outside; `curl -s http://127.0.0.1:7001/health` answers `ok`, a 503 is a
  halt. `ok` says the node has not halted, not that the chain commits: in a
  set short of two thirds of the power every node answers `ok` while the
  height stands (section 15).
- Under `RUST_LOG=info` a height logs `Decided round=0 height=N value=...` and
  `Height finalized with commit certificate height=N round=0
  total_signatures=K`; rounds above 0 at one proposer's turns: its clock.
- Alert on the table's lines, `the consensus engine stopped:`, `its votes
  count nowhere`, `not using the staged consensus key`, `is unreadable` (bit
  rot), `compacting wal.bin failed` (log kept whole), `WARN: peer`,
  `established inbound connections`,
  `proposal refused: ... before this node's clock` (section 10), `left out
  of the block` (section 3) and an exit. `the dry run's budget ran out after
  N of M envelope(s)` at this node's turns: its blocks are cut at a second of
  running them (trades past capacity, a ledger near a million accounts), and
  the rest go in the next block.
  `gossip to URL: N envelope(s) not sent`: that peer's client port is down;
  transactions still arrive. `gossip to URL: N post(s) refused, the last S
  (CODE)`: that peer does not take this node's posts, `p2p-stale` a clock more
  than a minute off (section 10), `p2p-not-in-set` a ledger behind the set's,
  no code a peer of another build (section 8). `p2p: N post(s) refused as CODE`
  is this node refusing posts; from a peer's address, read it as above.
- `ss -tn state established '( sport = :7001 )' | wc -l` stays well under
  `--client-max-connections`; a count at the cap with `/health` slow is one
  address or a proxy holding places: tighten the proxy's `limit_conn`, not the cap.
- **Metrics are off.** `--metrics` serves the engine's Prometheus page at
  `http://127.0.0.1:P/metrics`, P being `--metrics-port` or the port `init`
  wrote under `[metrics]` in `config.toml` (default 29500); the page is
  anonymous and the address is always loopback, so a scraper on the host reads
  it and anything further is a proxy the operator puts there; a proxy in front
  of it publishes how many members read recently
  (`edet_limiter_buckets{table="member_read"}`). `--metrics-port`
  is 1 to 65535, is not the client or consensus port, and without `--metrics`
  is refused. Alert on what the pinned Malachite exports (the names are the
  endpoint's, label `moniker`): `malachitebft_core_consensus_height` flat for
  a minute (an idle chain commits a block a second); `malachitebft_core_
  consensus_round` above 0 for more than a few scrapes (a proposer's clock,
  section 10, or a partitioned set); `malachitebft_core_consensus_connected_
  peers` below the set's size less one; `malachitebft_core_consensus_node_
  safety_failure` at 1; and a rising `..._equivocation_votes_total` or
  `..._equivocation_proposals_total`.
- **The node's own gauges are on the same page**, under the same `moniker`,
  each named `edet_` and read at the scrape. Alert on `edet_ledger_halted` at
  1 (sections 3 to 5; every read answers 503) and `edet_ledger_height` flat
  while the consensus height moves; on `edet_ledger_tip_age_seconds` past ten
  or so (an idle chain dates a block a second);
  `edet_ledger_generations_total` counts the blocks that wrote what a read
  serves. `edet_ledger_history_floor` is the lowest height the store still
  holds, what the node serves a syncing peer from (also `/network`'s
  `history_floor`): a validator whose height is below every peer's floor
  takes no block by sync (section 6). `edet_mempool_transactions` and
  `edet_pending_entries` are the two pools. `edet_process_resident_bytes` is the process's resident set, read off
  `/proc/self/statm` (Linux only, absent on any other system): alert on a climb
  that does not level over days. `edet_process_malloc_arenas` is the malloc
  arenas it holds, counted off `malloc_info` (glibc's default, up to eight a
  core), and `edet_process_malloc_trims_total` the times the node handed back
  what they held free, every 30 s (both glibc only, absent elsewhere): the
  unit sets no `MALLOC_ARENA_MAX`, since fewer arenas make the reads queue for
  their locks, and a trim count that stops rising is a trim thread that
  stopped. `edet_outcomes`, `edet_mempool_seen` and
  `edet_viewer_seen` are the tables a node keeps bounded, the first two at
  8,192 keys and 4,096 envelopes (a reading past its cap is a defect) and the
  third at 4,096 a seat and 16,384 more; `edet_engine_stream_sequences` is the
  transport sequence numbers the proposal assemblies hold, a few hundred at the
  most among honest validators (a count that stays above that is a peer
  streaming sequence numbers beyond a proposal's chunks).
  `edet_proposer_exclusions_total` counts the envelopes this node's proposer
  left out of a block because, applied, each would have left a state the
  audit refuses: it stays at 0, and every rise is a defect somebody found
  (section 3).
  `edet_cover_index_present` says whether the ledger keeps its cover index,
  the levels a cover search reads its routes off instead of building the
  ledger; it is rebuilt where a purchase would build the whole network and
  dropped by every epoch boundary, so it reads 0 for a while after each. Its
  counters, `edet_cover_index_builds_total`,
  `edet_cover_index_unheard_drops_total` (a write it did not hear: about one
  a day, the boundary's), `edet_cover_index_budget_drops_total` (a relabel
  past its budget: a release or a purchase that flipped the reach of a whole
  region, a town at its limit), `edet_cover_index_answered_total` and
  `edet_cover_index_declined_total`, are costs and never verdicts: every
  search the index declines today's search answers, alike. A budget-drop
  count that climbs with the purchases is a town whose seed is spent, and its
  past-capacity purchases cost what the whole search costs.
  `edet_store_written_bytes_total{file}` (`wal`, `certificates`, `snapshot`,
  `undecided`, `compact`) and `edet_store_block_bytes_total` are what this
  process has written to the store and the payload of the blocks among it: the
  five files' `rate()` over the blocks' is the write amplification, the bytes
  of disk a block's payload costs (`just soak` reports it over hours).
  `edet_limiter_buckets{table}` beside `edet_limiter_buckets_max{table}`,
  and a rising `edet_limiter_full_refusals_total{table}`: every bucket that
  table holds is mid-throttle and it turns new keys away, a flood on its
  surface (`read` a source and `read_prefix` its prefix, for what nobody
  signed; `member_read` a member's signed reads; `tx` and `pending` a signer;
  `dry_run` a viewer; `gossip` and `gossip_prefix` a source of `/p2p/` posts no
  validator signed; `gossip_validator` a validator's signed posts;
  `partner` a partner validator's page reads; `claim` and `claim_prefix` a
  source's failed claims of a partner's or a validator's key or a member's
  credential). Where the corridor service runs, per partner:
  `edet_corridor_line_age_seconds` growing past a few polls (the partner's
  line has not been read with evidence that counted: its nodes, its set,
  section 12) and
  `edet_corridor_unhandled_sends` that does not fall (sends the partner made
  that this ledger has not mirrored, forwarded or refused); per open
  corridor, `edet_corridor_sends_in_flight`, this ledger's sends neither
  settled nor lost. The mempool is also `mempool` on `/network`.
- On a node with a `[corridors]` table, alert on lines that begin
  `corridors:` (section 12).
- Height frozen and `ss -tn | grep 26600` empty: restart. A peer's DNS
  changed: names resolve at boot, so restart and check `resolved peer ... to
  ...`; a name that does not resolve refuses the boot.
- `du -sh DIR/edet-store`: two snapshots (`snapshot.bin` and the one it
  replaced, `snapshot.prev.bin`), the margin, up to a third more and a
  `wal.bin.compact` while a compaction runs beside the node; 26 MB for 61,771
  blocks on four validators. Keep `df -h DIR` clear of full: a failed write
  halts (sections 4, 5).
- Logs: the default filter (`engine_halt::DEFAULT_LOG_FILTER`) is `info` with
  the per-height consensus lines off (19 lines, 4.8 KB a height, 375 MB a day
  on four validators); `WARN`, `ERROR` and `HALT:` always print; `RUST_LOG=info`
  traces a height. Rotate with logrotate's `copytruncate`, or journald with a
  restart bounded so a halted node cannot loop (the desktop client watches,
  starts and stops a node run so, section 14):

```ini
[Unit]
StartLimitIntervalSec=1h
StartLimitBurst=3
[Service]
ExecStart=/opt/edet/edet-node malachite --home /var/lib/edet ...
LimitNOFILE=65536
Restart=on-failure
RestartSec=30
```

**Halts.** The store ends at the last height that passed.

| Cause | The line | 503 | Exits | Restart safe | § |
|---|---|---|---|---|---|
| Audit refused H | `HALT: the block certified at height H does not commit here: block H left the ledger in an impossible state: <clause>` | yes | yes | no | 3 |
| Panic applying H | `panicked at ...`, `HALT: ... applying the block certified at height H panicked (<message>)` | yes | yes | no | 3 |
| Loop panicked | `HALT: the consensus loop panicked (<message>)` | yes | yes | yes | 3 |
| Consensus log | `Safety-critical failure detected`, `HALT: the consensus engine stopped on a safety failure of its own log (<reason>)` | yes | no | set past H | 4 |
| Unreadable entry | reason `Corrupted WAL entry encountered` | yes | no | set past H, log aside | 4 |
| Replay diverged | reason `WAL replay entry cannot be applied: ... that does not match the recorded one` | yes | no | set past H, log aside | 4 |
| Value not held | `HALT: consensus decided height H for value V, which this node does not hold ...` | no | yes | set past H, log aside | 4 |
| Block refused | `HALT: the validators certified height H and this node's own check refused the block (Commit certificate for invalid value from Sync ...)` | yes | yes | clock right | 5, 10 |
| Block, certificate or snapshot write refused H | `HALT: the block certified at height H does not commit here: store: <i/o error>` (the block's own append or its certificate's); the snapshot at H is written beside its commit and refused at the next: `HALT: the block certified at height H+1 does not commit here: this node stopped at height H: the snapshot at height H was refused: <i/o error>`, block H on disk and H+1 not applied | yes | yes | disk sound | 5 |
| Store, set | `HALT: consensus decided height H with a certificate this node cannot verify ...`, `HALT: the block certified at height H does not commit here: <reason>`, `committed height H, and the set that decides the next one will not build` | no | yes | disk sound | 5 |

**Refused at open** (exit 1, nothing written, no `HALT:` line): `failed to open
the edet node store at DIR: store: corrupt store: snapshot digest mismatch`, or
the audit refusing the state it loads, an id space past any a ledger issues
among its clauses (`the ledger names an id space of N members ...`). The
snapshot was damaged or written by hand: carry a peer's (section 6).

## 3. The node halted on an invariant or a panic

**A proposer runs its batch on an exact copy of the ledger before it proposes
it**: the block's `begin_block`, every envelope through the commit's own
function, and the audit. An envelope that trips the audit, or panics, is left
out and the rest go on: the log says `proposer: height H: envelope X left out
of the block: applied, it leaves a state the audit refuses (<clause>)`,
`edet_proposer_exclusions_total` rises, the node refuses X for its window as
`ET-ING-006` and its signer reads that the node left the request out. Nothing
halts. **A `panicked at ...` line followed by that exclusion line, with no
`HALT:` line, is a dry run's panic**: the node caught it on its copy, left the
envelope out and did not halt, so an alert on `panicked at` reads the next
line before it pages. Collect what the halt below asks, with X, and send it
privately: it is a defect a fixed build must close.

What still halts the set at H: a boundary that leaves a refused state, from
which nothing can be left out (`proposer: height H: begin_block alone leaves a
state the audit refuses`); a validator on a build without the rule, which
proposes such an envelope in its slot; a panic outside a dry run (the loop, a
commit); and a transition the audit passes and is wrong, the rule being as good
as the audit.

Every validator applies the same block with the same code, so the set stops at
H together, block H off disk (the WAL append follows the audit); the clause or
panic is in the log, never served. Never restart in a loop (H halts again),
delete the store (nobody holds past H-1, and the evidence goes) or import a
snapshot from a node past H. Collect, and send privately (every amount is in
the clear):

```sh
grep -nE 'HALT:|panicked at' LOG             # the clause or the panic, verbatim
cat DIR/status.json                          # height H-1
sha256sum BIN                                # which binary
tar --exclude='*validator_key.json' -czf halt-H-$(hostname).tgz -C DIR .
```

The way out is a fixed build: every node stands at H-1, stopped, so each runs
its `upgrade` and starts (section 8); the first start replays H under the new
rules, and a second halt means the fix was not one.

## 4. The consensus log failed

A vote is fsynced to the log before it is sent and a restart replays it;
after a failed write the log may lack a vote already sent and a replay could
sign another, so the process waits for a person. Restart, or move the log
aside, only once validators holding more than a third of the power are past H
(an honest one has committed it; two of four equal validators): a vote cast
again at H reaches peers that moved on, and the node takes H by sync. Never
while the set is at H: bring another validator back first. Never restore `wal/` from a backup. `Corrupted WAL entry` can be an entry this
build cannot read back (an older build's, or an amount that is not a number,
refused before the log), not the disk; it takes the move-aside. So does a
power cut on a sound disk: the log's last writes, which no sync reached and
no message left on, can come back as zeros the engine reads as entries
(`just powercut`); the disk needs no repair. So does a
value not held (`which this node does not hold`), unless the node's own log
holds the block and the votes behind it: `BIN malachite adopt-undecided
--home DIR` then takes it (section 10). So does a replay that diverged (`re-derived a prevote at height H,
round R that does not match the recorded one`): the replay would sign a vote
other than the one the log records, a second signature for one step, and a
restart replays the same log and halts again.

```sh
curl -s http://127.0.0.1:7001/head           # 503 body: halted_at_height H
df -h DIR; dmesg | grep -iE 'i/o error|ext4|xfs|nvme'
kill <pid>                                   # no shutdown handler; the WAL is fsynced
BIN malachite log-aside --home DIR --peer http://PEER1:7001,http://PEER2:7001,http://PEER3:7001
```

`log-aside` takes H as this home's tip plus one, asks each peer's `/head` with
a fresh nonce (http or https, a client port this host reaches), and counts each
validator of the set this home's ledger names for H once, by the key that
signed the answer, where it attests a head at or past H: never this node's own
key, never a key the set does not hold (a validator that rotated its key after
H is not counted, and its line says so). Past a third of the power it renames
the log `wal/consensus.wal.at-H`, never over a file of that name, and deletes
nothing; below, it is refused and prints what each peer attested. It refuses a
home a running node holds and holds the store's lock through the move.

Repair the disk, or move the home, `wal/` included, to a sound one, and start:
`status.json` climbs and `/health` answers `ok`.

## 5. A certified block this node cannot commit

Retrying the height could equivocate, so the node stops; a restart replays the
log and judges the block again. A store I/O error: repair, restart (a block, certificate or snapshot the store could not take leaves the node
answering 503 until it is down, and after a snapshot the restart resumes at the height, the block being on disk; a frame a full disk left half written at the end of `wal.bin` or `certificates.bin` is cut at that start and kept beside the log as `<log>.torn-at-<offset>`, named
with its bytes at every start, `store DIR: N torn tail(s) ... are kept beside
them`, until the operator has read it and removed it). The peers
halted too: section 3. A refused block: fix the clock (`timedatectl`,
`chronyc tracking`), restart. Halted again with a sound clock, the ledger is
not the set's: move the store aside and carry a state (section 6):

```sh
mv DIR/edet-store DIR/edet-store.halted-at-H
```

The `protocol` stamp goes with it: a bare restart is refused (`this home
carries no protocol stamp`) and told to run `upgrade`, which on an empty store
snapshots genesis, so do not; `import-snapshot` stamps the home. Then `/head`
matches a peer's `app_hash` at one height.

## 6. A validator down

Peers keep `--prune-margin-blocks` (86,400 blocks: a day idle, less busy).
Down for less than the shortest margin: restart, it syncs, hundreds of blocks
a second (section 15). Beyond it nobody holds the gap: `status.json` stays
still, every peer's `edet_ledger_history_floor` (`/network`'s
`history_floor`) is past the block after its height, and the Node screen says
so (section 14); carry a state:

```sh
BIN malachite export-snapshot --home PEERDIR --out snap.bin   # a healthy peer, running or not; prints S
BIN malachite import-snapshot --home DIR --from snap.bin      # here, stopped
```

`installed the snapshot at height S` follows checks that the file names this
chain id and root salt, its state passes the audit, block S+1's app hash
commits to it and a certificate of the set it names decides that block (a
changed set prints a `note:`). It refuses a home at or past S (`would rewind
it`) or whose node runs (`held by another process`). Vouch for the file
yourself. The export takes no lock; if a snapshot lands mid-read, it says to
wait one block.

## 7. Keys

**Rotating**, no restart: `BIN malachite keygen --out
DIR/config/next_validator_key.json --prove --chain-id ID --member ADDR`, with
the chain id and the member's address as the wallet shows them, then paste the
printed key and the proof beside it into the wallet (`SetConsensusKey`). A
registration carries the key's own signature over the chain and that address
and is refused without it (`ET-ADM-006`), so a key that is published, or whose
peer id is, cannot be registered by anybody else. The proof is for that member
on that chain: another registration needs another. The log reads `validator N:
signing from height H with the staged consensus key HEX, which the ledger now
names`, and the old key counts for nothing in consensus from there (a
partner's corridor still counts its attestations until the partner's record
follows, section 12). Leave it staged: moved over `priv_validator_key.json` it
changes the peer id, and every validator replaces that entry and restarts.

**A key the ledger gives to another member**: `ET-VAL-005` at registration, or
`not using the staged consensus key HEX: the ledger gives it to member M` at
boot; the old key still signs. Only a holder of the key can have registered it
for M, so a copy of the file is held there: treat the key as leaked, move the
staged file aside, `keygen --prove` and register again (a row holds one
consensus key, so M releases the last when it moves).

**A compromised host**: kill it, take it offline; on a clean host `keygen
--prove` (the chain id and the member's address as above), `malachite init
--member ID`, start (it follows: `... which this node does not hold`), register
the key with its proof, hand out the new peer id and address (section 1). The
member's standing is untouched.

**Backups**: `priv_validator_key.json` (and a staged one), `config.toml`,
`genesis.json` (it carries the state-root salt), encrypted, offline; the store
comes from peers or a snapshot. Never let the consensus key out but into that
backup (two holders sign twice; a key in doubt is rotated, not restored);
never restore `wal/` (section 4); never put the member key on the host or its
backup (it signs `Accept`, `Sale` and `DeclareSeed` from the member's device;
boot refuses it: `... holds a MEMBER key`).

## 8. Coordinated protocol upgrade

`DIR/edet-store/protocol` holds `PROTOCOL_VERSION` (`crates/state/src/codec.rs`,
26 in this tree; a running node serves it on `/network` as `protocol`),
written by `init`, `testnet`, `import-snapshot` and `upgrade`; a build refuses
another stamp (`written under protocol V`) or none, naming this procedure. It
moves with what a block means: a transition, the encoding, the root, a constant
a transition reads, who proposes a round. A chain crosses to every stamp by the procedure below;
`crates/node/tests/malachite_upgrade.rs` walks it, once for a stamp that keeps
the state's shape and once across a change of it. **Protocol 26 kept the
shape of 25** (an IOU with a party that has left moves no date). **Protocol 25
changed the shape from 20**: a member keeps its count (`Member.count`), the epoch it was
suspended in (`suspended_at`) and a pending exit (`exit_at`), and a tenth and
an eleventh governed constant (`PassLife`, `CoverWindow`) entered them. **Protocols 21 to 24 kept the
shape of 20. Protocol 20 changed the shape from 17**: a seat records the member
standing behind its row's first purchase (`Seat.stood`). **Protocols 18 and 19
kept the shape of 17. Protocol 17 changed the shape from 16**: the ledger leaf
of the root hashes the governed constants, and a ninth (`StakeFraction`)
entered them. So a home stamped 16 to 25 crosses to 26 by the procedure below,
and for a home of 16's, 17's or 20's shape `upgrade` converts the snapshot at
the halt, a shape at a time
(`STATE_SHAPE_STAMP`, `crates/state/src/codec.rs`: the first stamp whose state
has the shape the build reads; `crates/state/src/shape.rs`: the shapes it
converts from), the chain keeping its id, salt, history and corridors. A home
stamped below 16 holds a shape no converter reads, and `upgrade` refuses it
before it opens the store (`a state shape older than any this build converts
... re-founded, a new genesis`), with the stamp and the store untouched.
`export-snapshot` and the bundle's read refuse a home or a file of any other
stamp than the build's. Two builds whose `/p2p/` admission differs refuse each
other's gossip (no reason code, or `p2p-no-credential`), consensus over libp2p
unaffected: while the set runs both, a transaction is proposed only by the
validators of the build that took it.

1. The operators agree a halt height H far enough ahead.
2. Every validator restarts on the **current** build with `--halt-at H`: it
   commits H, snapshots, exits cleanly with `HALT-AT: committed height H as
   asked`, and `status.json` reads H. A home at or past H with the flag is
   refused (`has nothing left to commit before the upgrade`).
   A validator still running below H once the others have exited is waiting
   for a block nobody is left to serve: a quorum commits H and exits without
   it. Start one stopped validator on the current build **without** the flag;
   the one behind takes H from it and exits, and then stop the one you
   started. Start one only, and one holding no more than two thirds of the
   power by itself: nothing without the flag may reach a quorum, or it commits
   past H.
3. All stopped, each runs the **new** build's `BIN malachite upgrade --home
   DIR`. Where the stamp keeps the state's shape it writes the stamp and
   nothing else, the halt's snapshot being at the tip. Where the shape
   changed it converts the snapshot (`converted the state at height H from
   the shape of protocol V to that of protocol W`): read with V's types,
   audited, held to the genesis, written in the new shape, the one it held
   kept as `edet-store/snapshot.shape<V>.bin`. Either way it prints `stamped
   DIR with protocol W at height H; the state's commitment there is ...`:
   **the operators compare the commitment, one value on every validator,
   before anybody starts**. It refuses a running home (`held by another
   process`). A home stopped another way is replayed under the new rules
   where the shape is kept, a block they read differently refusing there,
   and a snapshot written at the tip; where the shape changed it is refused
   (`a change of the state's shape is crossed at a halt`), so start it on the
   build that wrote it with `--halt-at`, then run `upgrade` again. A
   conversion interrupted (a crash, a full disk) is run again: it finds the
   snapshot converted (its header names the new shape) and finishes.
4. Each starts the new build without `--halt-at`; H+1 decides once more than
   two thirds of the power is back.

**What crossing to 25 does to what is signed.** A purchase signed for 24 does
not verify under 25, where it carries its offline terms, none or some: one
waiting signed in a pending pool or on a device across the halt is refused,
and is signed again. A send keeps its bytes. The cover window starts at its
genesis value, 7 epochs, in every converted home.

One height, because old blocks replayed under new rules give another root.
**A minority forgets**: it stays at H, then upgrades (stop, `upgrade`, start).
**A majority forgets**: the upgraded minority halts (section 5); the **old**
build's `upgrade` restamps it, replaying nothing, and the old build rejoins;
then agree a new H. Where the shape changed, first put the kept snapshot back
(`mv DIR/edet-store/snapshot.shape<V>.bin DIR/edet-store/snapshot.bin`): the
old build cannot read the converted one and refuses it (`snapshot digest
mismatch`), never decoding it. Nothing else reads the kept file; delete it
once the set has run past H. A build older than the stamp starts on any home.
A snapshot names its shape in its header, and a build refuses one of another
shape by name, because a snapshot of an earlier shape decodes without an
error and means something else; a snapshot in the earlier formats, which name
none, is read as the shape its home's stamp names. A corridor reads pages only from a
partner on its own stamp (`ET-COR-005`): agree a new stamp with every partner,
since a corridor is down from one side's move to a stamp until the other's.

## 9. Adding and removing a validator

**Adding**: the operator runs `keygen --prove` (chain id and member address as
in section 7), registers the key with its proof, hands out the peer id and
address; a `ValidatorPower` proposal passes at more than two thirds of the seed,
raised once the node runs and has synced. The home:

```sh
BIN malachite init --home DIR --genesis genesis.json --key priv_validator_key.json \
  --listen /ip4/0.0.0.0/tcp/26600 --peers <existing validators> --member ID
```

Every running validator, one at a time, each rejoined before the next; until
its restart a running validator refuses the new one (`WARN: validator peer
PEERID was refused at the consensus port`):

```sh
BIN malachite add-peer --home DIR --peer /ip4/198.51.100.7/tcp/26600/p2p/PEERID
ufw allow proto tcp from 198.51.100.7 to any port 26600
# restart; add the new client URL to --client-peers
```

Every entry carries the validator's address (`/ip4`, `/ip6` or a name
resolved at boot), which `init` and `add-peer` refuse to write without. The
restart that reads the new entry also resizes the node's transport to the
larger set.

Its `Starting new round` lines turn `role=None` to `role=Validator` when seated.

**Removing**: a `ValidatorPower` of 0, refused below the floor (`ET-VAL-002`,
four on a real chain), so at four a dead institution's validator stays until
a fifth is seated. A lost consensus key is no removal: the member key
registers a new one (section 7). The others drop its `persistent_peers` entry
and firewall rule, restarting one at a time.

## 10. Clocks

A validator votes for a block dated at most 600 s ahead of its clock
(`block::MAX_FUTURE_SKEW_SECS`) and at most 600 s behind it
(`block::MAX_PAST_SKEW_SECS`); a block time never goes back. The second bound
is asked of a live proposal only, never of a block taken by sync.

- **Ten minutes slow**: it refuses another proposer's block, the quorum
  decides it, and it halts (`HALT: the validators certified height H and this
  node's own check refused the block`) and exits. Fix the clock and restart:
  it takes H by sync; still slow, it halts again.
- **Ten minutes fast**: its blocks are refused and round 0 times out at its
  turns (`Starting new round height=N round=1`), and it refuses every other
  proposer's new block (`proposal refused: height H value V is dated T, N s
  before this node's clock`), so it votes for no new block and follows by
  sync, taking part only in a round that re-proposes a value more than two
  thirds of the power prevoted (below). Fix the clock; no restart.

Keep NTP on: `timedatectl set-ntp true`; `chronyc tracking` shows the offset.
Restart a halted set with sound clocks: the block that resumes is taken only
dated within 600 s of each voter's clock, so it falls on the day the set
resumed, or on the day before when the set resumes in a day's first 600 s,
and the days between are paused (`pauses` on `/network`).

**A validator that came back after more than 600 s** judges a value the others
locked while it was away by its age, unless more than two thirds of the power
prevoted it. The re-proposal publishes that polka's certificate ahead of the
value and the validator's vote keeper holds it, so the validator votes for the
value and says so: `proposal accepted past the age bound: height H value V is
dated T, N s before this node's clock, and a polka for it stands at round R`.
It may refuse the first re-proposal, before the certificate reaches it, and
takes the next. A height that still will not finish is a returning validator
that cannot read the polka: its log keeps saying `proposal refused: ... the
value was proposed while it was away`, or `polka for height H value V not
read` (the vote keeper did not answer within half a second). Carry the value
to it:

```sh
BIN malachite export-undecided --home PEERDIR --out value.bin   # a validator that holds it, running
BIN malachite adopt-undecided --home DIR --from value.bin       # the returning one, stopped
```

The export reads a copy of the peer's consensus log beside its node and writes
each value it holds for the height that more than two thirds of the power
prevoted, with the signed prevotes (`carried value V for height H: a polka at
round R`). The adoption checks it all again against this home's own ledger: the
file's protocol and chain, the height (`already committed`, or `behind, sync it
first`), each block's encoding, its amounts, the screen a vote asks but its age
(app hash, time, signatures, validity), and the prevotes against the set the
ledger names for H, the bar the vote keeper's polka is held to; a wrong, stale
or hostile file adopts nothing. It prints `adopted value V for height H`, the
round and the power behind it, and writes the value beside what the home held
in `DIR/edet-store/undecided.bin`. Start it: it takes a value it holds without
asking its age. A validator whose own polka read timed out holds the prevotes
itself: `adopt-undecided --home DIR` without `--from` reads its own log. A
restart holds only the blocks of that file it would vote for, and names each
one it drops (`undecided cache: value V dropped: ...`).

## 11. A third of the power lost for good

A commit needs more than two thirds of the power, and the set changes only by
a block the old set commits, so a third gone for good — hosts destroyed,
institutions dissolved, keys lost — is a ledger nothing on it repairs: the
heights stand still, every read answers the last height, no proposal enacts.
The way out is a ceremony that founds a NEW chain from the last certified
state. The state is copied, never edited: the new chain has a new id, a fresh
salt, the validator set the ceremony names and the consensus keys it registers
for them, and nothing else moves — every balance, debt, leg, tally, seed,
proposal and stamp stands, the ledger's epoch continues, and the first block
records the days the chain did not run as a halt (`pauses`), so nothing fell
due meanwhile. Its authorization is the seed members', signed from their
wallets; the tool counts them and every node checks them again at boot, so a
mistake surfaces with an operator at the keyboard.

1. **Export** the certified state from a surviving validator, running or
   stopped: `BIN malachite export-snapshot --home DIR --out old.bundle`. The
   bundle carries the last snapshot, every certified block above it up to the
   last the node committed, its protocol stamp and the exporter's head height
   (the highest block its store held); nothing committed is lost.
   A chain that stopped exactly at a snapshot's height has no certified block
   above it and is exported from the snapshot before it, which every home
   keeps (`snapshot.prev.bin`); one that stopped at its first snapshot's
   height has nothing earlier and cannot be exported from that home, a chain
   minutes old. A home stamped with another protocol than the build's, or
   none, is refused: export with the build that wrote it. Which bundle to
   trust stays the operators' judgement, unlike a value carried for one
   height (section 10), which the set this ledger names checks: a
   self-consistent fabrication passes every check, and where a bundle came
   from is not in the file.
2. **Agree the new set.** An operator who stays keeps its key; one whose host
   is gone runs `keygen` on a clean host; a member who has never validated
   runs `keygen` too. **Every validator proves its key for the NEW chain id**
   and the member's address as the wallet shows it (`BIN malachite keygen ...
   --prove --chain-id NEWID --member ADDR`, or `malachite prove --key FILE`
   with the same flags), a key the ledger already holds for the member
   included: the proof is the operator's consent to a chain it may never have
   heard of, and the member's old registration is not. Every validator is a member already on
   the ledger that the write gate would let write (the standing a key rotation
   costs), and the floor the old chain held (`min_validators`), never fewer
   than four, holds.
3. **Print the request**: `BIN genesis recover --from old.bundle --chain-id
   NEWID --validator ADDR:MEMBERKEYHEX:CONSENSUSKEYHEX:POWER:PROOFHEX ...
   [--day YYYY-MM-DD]`, no `--out`; a validator without its proof is refused
   (`with no proof of possession`, naming the command and the address, and
   saying whether the ledger already holds the key). A genesis file written
   before every entry was asked a proof still boots: a key the member's row
   already holds loads without one, and a proof the file does carry is checked.
   It verifies the bundle (the audit, every block's
   app hash, every certificate against the set the state names), refuses one
   written under another protocol by name (`written under protocol V, this
   build speaks W`: a bundle is read only by a build of the protocol it names,
   and a chain re-founded from it crosses to a later build by section 8), and prints the
   REQUEST code `edet://recovery?…`, which carries the new set itself, each
   validator's consensus key and power, beside its fingerprint. **A request of
   up to 51 validators travels as one QR code a member's wallet scans** (drawn
   at error-correction level L, `qrencode -l L`; measured on the longest
   request, every power at the ledger's ceiling); above it the seed members
   paste it, and it is never split. The command says which, and prints the halt
   day, the exporter's head beside the height the bundle certifies (a
   WARNING where the head is above it: the bundle is a state the exporter had
   moved past, so export again from a home that holds the certificates), the
   bar in force and the roll, each seed member with the seed it votes with. The address names a member already on the ledger and the member key
   is one of theirs; the chain id differs from the old one and does not start
   with `edet-dev` (the harness chain is never re-founded).
4. **Gather the assents.** Send the request code to the seed members. Each
   pastes or scans it in the wallet's Requests intake (the buyer's-code field,
   the one place a code is taken in). The wallet recomputes the set's
   fingerprint from the validators the code carries and refuses a code whose
   set does not hash to it, and its card shows every validator of the new set,
   by the member the ledger registers its key for where the surviving
   validators confirm that member's row (else as a key), with its power and
   its share of the power: **each seed member compares that roll with the set
   the operators agreed in step 2 and signs nothing else**. The wallet
   confirms the height and the commitment against the surviving validators, refuses a request for another
   ledger or a day in the future, refuses a request for a block below the
   highest this device ever saw the validators confirm on that ledger (the
   card names both heights: the ledger had moved on from the block asked, and
   no aged-out set changes that), signs with the member key, remembers what it
   signed (a later request for the same block as another chain, or under
   another set, says so before it is signed: two re-foundings of one state
   split the community, and a first that never started is a reason to sign a
   second, so it is a notice and not a refusal), and hands back an ASSENT code
   `edet://recovery-assent?…` to send back by any channel. Only a
   seed member's signature counts; a suspended one cannot sign. The card lists
   what each declared node answered and marks the ones that contradict the
   request. A surviving validator unwilling to see the ledger re-founded can
   sign a head past the certified one, and holding more than a third of the
   power it makes every card read contradicted: **a member whose card says
   contradicted while the operators say the chain stopped at H removes the
   contradicting validators' URLs in Settings and reads the request again**;
   on the honest survivors alone the head reads unconfirmed, signed on your
   word as below. A wallet's
   known set ages out a month after it was last confirmed, and a frozen set
   confirms nothing more, so past a month of standstill — always on the
   more-than-half path — the request reads as unconfirmed and the member
   signs on your word: give them the height and commitment with the code,
   which any surviving node's `/head` serves and an operator can read out.
5. **Write the genesis**: the same command with `--assent CODE` for each (or
   `--assents FILE`, one per line) and `--out genesis.json`. The bar is the
   one a `ValidatorPower` vote takes on a running chain: more than two thirds of
   the live roll at the certified height — each seed member's declaration less
   its stale levy debt, nothing while its vote has lapsed for silence, an
   assent counting whole as an assent on the chain restores a lapsed vote —
   or, once the chain has stood still more than three terms past its last
   block, more than half of it. So at most one re-founding can ever meet it:
   a community with more than two thirds of its live seed alive re-founds at once, one
   with more than half waits the terms, one with less is gone. Below the bar
   it refuses and prints how far the assents reach. **The bar is bound to
   observed time.** The day is the one the assents name, and the tool and the
   boot count the standstill from it, but what makes the days true is the
   voters' own clocks: every validator refuses, live, the new chain's first
   block (height 1) dated before the recovery's day, logging `this chain is
   recovered from day D`, and a synced block is followed whatever its date.
   So a recovery dated three terms past a halt founds nothing until the
   validators' clocks reach that day: the lowered bar is not founded on a
   date chosen ahead of the clocks. The tool warns of a day in the future
   and the wallets refuse to sign one. A validator at a third of the power
   or more is refused unless `--allow-blocking-power`, as at a founding, and
   the file records it.
6. **Found it** as section 1 from step 3: hand `genesis.json` to the operators
   privately and publish only its `sha256sum` and the fingerprint the command
   prints. The file embeds the bundle, so it is large and it is the whole
   ledger, every member's exact figures, beside the new salt: it is as
   confidential as a snapshot, kept encrypted and offline. `init` every home
   from it; firewall the new set; start them with their clocks right (section
   10): until the recovery's day has come by them, no first block is accepted.
   The founders of the re-founding read the roll and the new set `init`
   prints, as at a founding (section 1, step 3). Each node re-verifies at boot
   the bundle, the assents, every new key's proof and a third of the power the
   file does not record; a file altered by one byte is refused there. What the
   boot proves is that the file is consistent with itself — the set its own
   state names certified it, the roll that state names assented — not that it
   is the real old chain: a fabricated chain carrying fabricated seed members
   passes every check, as an imported snapshot does. What ties a re-founding
   to the real chain is the members, whose wallets confirm the height and
   commitment against the surviving validators before they sign, and the
   operators, who vouch for the file as for any snapshot they carry. Every
   boot of the new chain replays the whole bundle, seconds on a large ledger.
   The new chain starts at height 1, and `/network` serves `recovered_from`
   (the old chain id, height, commitment and day) beside `pauses`.
7. **Move the members**: publish the new network code
   (`edet://network?c=NEWID&n=…&v=FINGERPRINT`); every member scans it in
   Settings as for any network. The identity carries over, the same member
   ids, keys and addresses and every row as it stood. Old envelopes do not:
   a signature is bound to the chain id and is refused on the new ledger, so
   a request that waited for a signature is asked again.

What it does not do: it does not tell a third that is away from one that is
gone — more than two thirds of the live seed can re-found a chain whose set is merely
unwilling, and a chain not frozen keeps running beside the new one, each with
its validators' attestations, the members choosing by what they declare; it
does not touch the seed member nobody buys from, nor the lone signer under
silence, whose acts carried only by others' silence wait three terms and whose
own raise needs another seed member's assent; it never
re-founds `edet-dev`; and a bundle is read only by a build of the protocol it
was written under (a bundle is converted by nothing: the chain re-founded from
it crosses to a later build by section 8).

## 12. Corridors

A corridor joins this ledger to a partner ledger: one ordinary member row on
each, operated by that ledger's own validators, across which a payment is a
send here and a mirror there (the paper's §Corridors, the rulebook's section
14): a corridor carries funded payments only, and credit stays between members
of one ledger. Nothing of the partner's state enters this one; what this
ledger records of it is the partner's validators' consensus keys with their
power, and a read of the partner counts as evidence when keys holding more
than a third of that power signed it (more than two thirds for a new set),
each at the height its own node answered at. A node's corridor service fetches the evidence and
submits what it finds; the ledger checks it again. A payment may also name a
route past the partner, and a ledger with corridors to both sides carries it on
as a hub, where its corridor onward has the forwarding dial on (below).

**The operator's config.** In `DIR/config/config.toml`, on every validator's
node that should run the service (one honest one is enough for the corridor to
move, and each that runs it submits its own envelopes, of which the first to
commit wins and the later are refused):

```toml
[corridors]
poll_secs = 5          # default 5, at least 1

[corridors.partners]
"edet-partner" = ["http://a.example:7401", "https://b.example:7401"]
```

The key is the partner's chain id, which must be URL-safe (letters, digits,
`-`, `_`, `.`, `~`): it is written into the path the partner's validators sign,
and the ledger compares that path byte for byte. The value is the client URLs
of as many of the partner's validators' nodes as you can reach, http or https
(the node's client speaks TLS against the public roots it carries; nothing it
checks rests on TLS, the evidence is the partner's signatures).
Every read goes to every URL, and the evidence is the attestations that signed
identical bytes, each at the height its own node answered at (a node a few
blocks behind still counts), so one URL is enough only for a partner whose one
validator holds more than a third of the power. **The list is yours**: nothing the
partner serves adds to it, because a cross-check whose peer list comes from the
party checked is circular. The table is read at start, so a change takes a
restart; one that cannot be run (no URL, a URL that is not http(s), an id that is
not URL-safe) stops the node with `config.toml [corridors] cannot be run: ...`.

**Reading as a validator.** The partner serves a page of its sends to this
chain (`/corridor/<us>/sends?from=<n>&limit=<l>`, what the service reads to
mirror, forward and refuse) and a page of how it handled ours
(`/corridor/<us>/mirrors?from=<n>&limit=<l>`, what it reads to settle) to the
validators of the set its ledger records for this chain, in the clear and attested, and to
anybody else as a 404; a send by number (`/corridor/<us>/send/<n>`) to those
validators the same way and to the payment's sender and beneficiary sealed; this
node serves ours the same way. A page holds the sends from `from`, at most
`limit` of them (1 to 1,024, a 404 otherwise) and never past the line's next
number, cut where the next row would take it past 8 KiB, so the service reads
on from its last row; a number no longer in flight, settled or given up, is a
row `lost`, and a page past the line is empty and says where the line ends. A
page of mirrors holds the same numbers' handling, `mirrored`, `refused` or
`pending`, cut at the same bound. Each costs a page of the read budget, by the
`limit` the query decodes to, and a recorded validator's credential draws it from
a budget of its own key, so anonymous reads from its address do not starve the
service; the single `/corridor/<us>/mirror/<n>` stays for readers. So the service signs each such read
with the viewer credential a member signs, in its key-addressed form
(`x-edet-viewer-key`), naming the consensus key the ledger names for this node now
and no node to read (one credential goes to every partner URL); that key signs nothing off consensus but such a credential. Two
consequences. **A follower holds no consensus key**: it runs the set, unit and
rate duties and no mirror, forward or settlement, and says so once (below); run the service
on a validator's node. **A key the partner's record does not name yet** (this
validator was added, or rotated, and the partner's set update has not followed:
compare the partner's `/corridors` `fingerprint` for this chain with ours on
`/network/validators`) is answered 404, as by a partner that has not opened its
side of the corridor, and the service cannot tell the two apart, so nothing is
logged; the corridor moves on
the other validators' nodes until the update lands. A plain `curl` of a send is
a 404 too: read a corridor's state on `/corridors` or `/corridors/<P>`
(`sends_in_flight`, `next_mirror`, `handled_ahead`, `forwards_pending`) or a
send with a signed read.

**Rotating a consensus key with a corridor open.** The partner's record names
the key this validator rotated from until the partner's set update lands, and
that update needs more than two thirds of the record, so a validator holding a
third or more of it (one of three equal validators: the other two hold exactly
two thirds, not more) could never be followed through its own rotation. So a
validator attests the views a partner reads (`/corridor/...`,
`/network/validators`) under the keys its ring still holds besides the one the
ledger names, at most four, in the header `x-edet-attest-prior`: after a
rotation (section 7), the key it rotated from. It adds no trust, since the
record trusts that key until it follows. The ring holds the old key for as
long as the new one stays staged (section 7). A validator re-keyed on a clean
host after a compromise holds only the new key: where it held a third or more
of a partner's record, that partner follows by a repointing to the same chain id
(below), not by a set update. **Change less than two thirds of the power at once**:
a changed set is also vouched for by the recorded validators who attested it, who
must hold more than a third of the NEW set's power, and a validator attesting
under the key it rotated from is not in the new set, so validators holding two
thirds of the power or more that all rotate or leave at once leave too few standing
behind it (`ET-COR-010`); that partner is followed by a repointing.

**Opening.** A corridor is two rows, so open both sides before anybody sends: a
send to a partner that has not opened its side waits.

1. Read the partner as its operators publish it, from several of its nodes: `curl
   -s PARTNER/network/validators` (the chain id and each validator's consensus
   key and power, sorted by key, the same bytes on every validator),
   `PARTNER/corridor/unit` (its chain id and `v_base_minor`, its reference
   denomination in its own minor units) and `PARTNER/head` for the height.
   Compare with the fingerprint the partner
   publishes out of band, in its network code (`edet://network?c=ID&n=...&v=FINGERPRINT`).
   The ledger records whatever the vote carries and checks none of it against
   the partner, so this comparison is the check. The wallet's corridor form
   reads the same way: given the partner's network code (or its nodes'
   addresses) it reads every node, counts an answer only where its attestation
   verifies over the bytes served under a key of the set that answer names,
   believes the set its counted answers hold more than a third of the power of,
   and proposes the smallest height they attested, so no single node records a
   height no update could pass; the fingerprint stays the voters' check.
2. A member with something to lose proposes `OpenCorridor` with the partner's
   chain id, that set, that height, that unit and the forwarding dial
   (`forwarding`, below: off unless this ledger is to carry payments on to the
   partner) (`open_corridor` in
   `crates/node/tests/malachite_corridor.rs` builds one from the reads).
   Opening is in the two-thirds class, like a change of the validator set: it
   chooses whose signatures count as evidence here and whose purchases this
   community's row will carry. `GET /proposals` serves the `partner_set`,
   `partner_height`, `partner_unit` and `forwarding` the vote carries as
   `open_corridor`;
   each seed member reads them against the partner's own publication before it
   assents, and the proposal enacts at more than two thirds of the live roll. A proposal refused with
   `ET-COR-008` names this chain, a corridor already there (a closed one too),
   a chain id a URL path cannot carry unescaped (alphanumerics and `-` `_` `.`
   `~`), a unit under one minor unit, or a set that is empty, powerless, names
   a key twice or **holds more than 96 validators**: 96 is what a two-thirds set
   update fits under the transaction limit with, and a larger partner could not
   be followed.
3. After it enacts, `GET /corridors` lists it: `status` `open`, the `fingerprint`
   of the recorded set (compare it with the partner's published one),
   `partner_height`, `recorded_epoch` (the epoch the vote enacted),
   `next_send`, `next_mirror` and `handled_ahead` at 0,
   `sends_in_flight` and `forwards_pending` 0, `forwarding` as the vote set it,
   `rate_ppb` 1000000000 (one to one), `partner_unit` and `unit_height` as the
   vote carried them. Add the partner to `[corridors.partners]` and restart.

A corridor covers nothing until members of this ledger have staked its row, by
paying across it or by listing it among the beneficiaries of their proceeds, so
payments into this ledger arrive as IOUs the beneficiary bears until then.

**What a mirror costs.** It is priced as a sale is, and the partner's members do
not write here at the partner's price: its work bond is charged to the row's
budget first (its free allowance, then a bond on its headroom, its negative debt
and the seed's reach into it) and to the seller, the only signer, where the row
cannot pay it. **The row pays only a mirror that can apply**: one the ledger
refuses for what it shows (the seat unit, an amount at dust or past the ceiling,
a seller that has exited, a key spoken for, a term outside the bounds) is the
seller's to bear, and a suspended seller bears its own where the mirror books a
remainder, since whether the row's cover leaves it no IOU is not seen at the
gate; a mirror that books nothing is the row's. Where neither can, the mirror
is refused with the codes of any bonded write (`ET-BND-001`, and `ET-BND-006`
when a newcomer's seat is not backed), and the send is refunded after the wait. A first payment to a key with
no row here pays at least the seat unit here, at the corridor's rate, or the
mirror is refused (`ET-COR-011`) and the send refunded: seats are a stock on the
row's reach. The seat unit a sender's pay form shows is the sender's own
ledger's, so a first payment that pays less than ours is refused at once. The
service does not offer the beneficiary an entry it knows the ledger would
refuse: **where the mirror provably cannot apply** (a beneficiary
key no signature verifies under, a member that has exited or is suspended, a key
spoken for by a rotation waiting out its veto window, a first payment that pays
under the seat unit here, an amount that pays dust here) **it submits the refusal
at once**, and the send
does not hold its place in the window. Any other send waits for its
beneficiary, holding its own place and no other's: the refusal counts the wait
from the later of the send's day and the day its number entered the window (the
opening, for the window's first 1,024 numbers, or the day a move of the
watermark brought it in), so a send that waited outside the window behind a
flood has a wait of its own. A member
may have **two payments waiting more than a calendar day per corridor**
(`ET-COR-012`) and any number fresher, a fresh payment bounded by its funding
alone; a payment to a key that is no point on the curve, or naming a route that
cannot stand (`ET-COR-016`), is refused when it is made. Named: a member funded
to a window of the partner's seat unit can hold the partner's window for a day
before the cap bites, and for the wait after it before the refusals free it;
the window stays the hard bound.

**The rate.** `/corridors` serves `rate_ppb`, what a mirror here pays for one
of the partner's minor units, in billionths (1000000000 is one to one, what the
opening writes); a mirror pays `floor(amount × rate_ppb / 10^9)`, and the pending
entry tells the beneficiary that figure (`corridor.amount_paid_minor`) at the rate
the mirror signs (`corridor.rate_ppb`, the transaction's own `rate_ppb`): the
seller signs the rate, and a mirror at another rate is refused (`ET-COR-014`), so
the service replaces an open entry when the ledger's rate moves, and a mirror
signed just before a rate vote landed is refused and offered again at the new
rate. A
`CorridorRate` vote at half the live seed moves it, within a factor of two of
the rate in force at the proposal and at the enacting assent (`ET-GOV-012`),
from 1 to 2^40 billionths (`ET-GOV-003`), once per corridor per governance
cooldown (`ET-GOV-004`), on an open corridor (`ET-COR-001`). A re-denomination
here multiplies every corridor's rate and the rate of every open rate vote, and
is refused (`ET-GOV-006`) where a rate would floor to nothing. Beside each open
row, `partner_rate_ppb` is the partner's rate for its corridor to us, as this
node's service last saw more than a third of the recorded set attest it on the
partner's own `/corridors/<us>`: this node's word and nothing the ledger holds, `null`
until it has, and what a sender's wallet shows as an estimate.

**The partner's unit.** A duty of its own reads the partner's `/corridor/unit`
(signed as this validator, as the set and the rate are) and, where more than two thirds of the recorded set attested a
`v_base_minor` other than `partner_unit` at a height past `unit_height`, by a
factor inside the re-denomination band (0.6065 to 1.6487, with a minor unit of
slack for the figures being floored),
submits the unsigned `CorridorPartnerUnit`, which records it and divides the rate
by the partner's factor: a partner that re-denominates moves no real price
across. A partner's own re-denomination is held to the same band, so one step
follows one re-denomination; a unit that moved further between two reads (the
partner re-denominated twice before the duty read it) is refused
(`ET-COR-013`), and a repointing of the corridor to the same chain id, with the
unit read, re-anchors it. `partner_unit` and `unit_height` on `/corridors` move with it, and the
second update is refused (`ET-COR-013`) since the height and the unit it must
move past are its own.

**Forwarding: running a hub.** A send may name a route of up to three chains
past its partner. This ledger carries a send routed through it on to the
route's next chain only where its own corridor to that chain has the
**forwarding dial** on (`forwarding` on `/corridors`): the outbound corridor's
dial, "this community forwards onward to this partner, for any partner's
members". Off, such a send is refused here after its wait (`ET-COR-015`) and
refunded to its sender on its own ledger. The opening and repointing votes
carry it (`forwarding` in `OpenCorridor` and `RepointCorridor`), so a hub
opens each corridor with it in one vote; `CorridorForwards` flips it at half
the live seed, either way, with no cooldown, on an open corridor only
(`ET-COR-001`). Nothing is charged for forwarding, ever.

What the dial puts at stake: a forward (`CorridorForward`, unsigned, submitted
by the service) is a purchase by this ledger's row for the ledger the payment
came from, the inbound row, from its row for the next chain, the outbound row,
funded only (what the outbound row owes the inbound one, then the inbound
row's negative debt, then its cover at the chain's term; the rest
`ET-COR-002`), staking nobody. So this ledger's seed stands behind a partner's
members' payments onward exactly as far as this ledger's members have staked
the inbound row. It is priced as a mirror, to the inbound row's budget alone:
a row that cannot pay the bond is refused at the gate (`ET-BND-001`) and the
send waits. The inbound row may have at most 64 forwards waiting more than a
calendar day on one outbound corridor (`ET-COR-012`), since this ledger cannot
tell the partner's members apart and the partner caps each of them. A route
that cannot stand from here (`ET-COR-016`: too long, a chain twice, this chain
or the partner it came from) is refused at once. The forward records a send of
this ledger's own toward the next chain, numbered in its order, whose page row
names the number it carries on (`forwarded_from`), and the partner's number is
handled at once, reading `pending` on the mirrors page until the onward send's
word.

The outcome follows the onward send, through the settle duty on the outbound
corridor: mirrored there, the partner's number reads `mirrored` here; refused
there, the outbound row refunds the inbound row and the number reads
`refused`, so the partner refunds its sender; an onward send lost (unsettled
for the retention less seven calendar days for every hop the payment has
already made, so that the hop before still holds its send in flight and
refunds it, or the outbound corridor closed) reads `refused` too, the
inbound row bearing it as any sender bears a lost send. `forwards_pending` on
`/corridors` counts the partner's numbers forwarded and waiting on that word.
**Named cost**: where the next chain did mirror an onward send and no node of
this ledger settled it within the retention, the sender is refunded and the
beneficiary was paid too, borne by the inbound row and the next chain's row
toward us, bounded by this ledger's standing. Run the settle duty without a gap
on a hub, and alert where `forwards_pending` on an inbound corridor and
`sends_in_flight` on the outbound one grow together for days: the settlements
toward the next chain are not landing.

**Routes.** `GET /corridor/route?to=<D>` on a node answers how this ledger
reaches chain D: `direct` where it has a corridor there, and under `via` the
configured partners that hold an open corridor to D with their dial on, with
the rates this node last saw (`rate_ppb`, `partner_rate_ppb`,
`onward_rate_ppb`). It reads each configured partner's `/corridors/<D>`, at
most 128 partners, each answer attested by more than a third of the set this
ledger records for it, and keeps an answer five minutes. **`&hops=2` goes one
partner deeper**: where the first level names nobody and this ledger has no
corridor to D, the node asks each configured partner's own node for its plain
`/corridor/route?to=<D>` (so the partner searches one level and nothing recurses
further), at every URL configured for it, attested by more than a third of the
same recorded set, and names under `via` one entry for each (partner, `next`)
where the partner's own partner `next` forwards to D, with `next_rate_ppb`
(`next`'s rate toward the partner) and `onward_rate_ppb` (D's rate toward
`next`), the partner's node's word. Those reads wait up to six seconds (twice
`READ_TIMEOUT`, the partner runs its own search inside the request), are kept
five minutes apart from the first level's (each cache holds at most 16,384
answers and 16 MiB, the oldest going first), and are priced to the reader a page
each, as the query decodes (an escaped chain id costs what the plain one does);
`hops` is 1 or 2, else 400, and `hops=1` is the answer it always was. A
partner's search is attested like its rows, so the corridor service must run on
more than a third of that partner's recorded power: a validator that runs none
answers an empty search, and enough of them outvote the one that searched. The rate duty reads
the partner's `/corridors/<us>` and records its rate and its dial toward us
(`partner_rate_ppb`, `partner_forwarding` on our `/corridors`: this node's
word, not the ledger's). **The duties' reads are signed, the searches' are
not**: the set, the unit and the rate are read as this validator, which the
partner charges to that key's own budget as it charges a page, while the
reads a search makes go out anonymous and spend this node's address alone,
so a flood of searches here cannot starve the confirmation of the set until
the record lapses. A beneficiary's pay code names the hubs that forward
to its ledger (`h=`), and a sender's wallet routes straight to a partner's
member, through a partner that forwards to the beneficiary's ledger (route
`[D]`), or through a partner that forwards to one of those hubs (route
`[H, D]`), or through a partner's partner that forwards to D or to one of those
hubs (routes `[N, D]` and `[N, H, D]`), the fewest chains first, showing the
route and the rates as estimates. A hub never chooses a route; the search is
two partners deep and the wallet plans up to the three chains the ledger
admits. A hint two partners deep is the partner's node's word, and every hop
is checked by its own ledger when the send is forwarded.

**Both sides run one stamp.** A sends or mirrors page carries `protocol` and
is read only by a ledger on the same stamp (`ET-COR-005`), since a reader on
another stamp may read its rows another way; a corridor is down from one
side's move to a stamp until the other's.

**Watching.** `GET /corridors` (anonymous, in the clear, a page of at most
256 corridors by partner id, the next from `?after=<last id>`; `GET
/corridors/<P>` serves one): `next_mirror` is the
watermark, the smallest of the partner's numbers not handled here, and rises as
the numbers from it are handled; `handled_ahead` counts the numbers past it
mirrored, forwarded or refused already while it waits. Each number is handled once, in any
order, inside the window of 1,024 numbers from the watermark, so a
`next_mirror` that stands still while `handled_ahead` grows is the one send at
the watermark not handled yet, usually one whose beneficiary has not signed,
holding its own place for its wait while the sends behind it are mirrored
around it. `sends_in_flight` falls as ours settle,
`partner_height` rises with each set update, `recorded_epoch` with each one too,
the same set read again among them (below), `unit_height` with each unit
update. The service logs to stderr, one
line per refusal, quiet while a line stays the same and said again every five
minutes while it persists. Alert on `corridors:` lines:

| The line | It means |
|---|---|
| `corridors: watching N partner(s), every Ns` | the service started |
| `corridors: P: send n awaits KEY's signature to be mirrored` | the pending entry for that number is open for the beneficiary (normal: one for each number waiting, so a beneficiary with several payments waiting has several); it signs it through `/pending/sign`, and 3 calendar days after the later of the send's day and the day its number entered the window the service submits the refusal itself |
| `corridors: P: PATH: refused: ET-COR-004 ...` | the partner's answers did not assemble into evidence; the reason names an attestation set aside (a key outside the recorded set, a signature that does not verify), or that no validator answered, or that the answers agreeing on one body are not above the third (above the two thirds for a set or a unit). A partner whose set has moved is under the last heading of this section |
| `corridors: P: this node holds no consensus key the ledger names, so it cannot read the partner's sends and mirrors, ...` | a follower, or a validator whose key is not loaded: the partner answers its reads of sends and mirrors 404, so it neither mirrors nor settles; another validator's node must run the corridor. The set and unit duties still run |
| `corridors: P: /corridor/unit: refused: ET-COR-013 the partner's unit moved from A to B minor units, and the rate of R billionths would fall to nothing or past a u64` | the partner re-denominated by a factor the rate cannot follow; rate votes, a step at a time, bring the rate to where the unit can follow it |
| `corridors: P: /corridor/unit: refused: ET-COR-013 the partner's unit moved from A to B minor units, a factor outside the band a re-denomination is held to` | the partner's unit moved further than one re-denomination can between two reads (or the partner serves a figure that is not a re-denomination); read its `/corridor/unit` and `/params` before acting, and where it did re-denominate, a repointing to the same chain id with the unit read re-anchors the unit and the rate |
| `corridors: P: send n: nothing can be done: ...` | the partner's page reports a send the ledger has not handled as settled (mirrored, refunded), so neither a mirror nor a refusal can apply; the two ledgers disagree about a number, and the operators of both look. A send it reports `lost` is refused at once, without a line |
| `corridors: P: PATH: the page no longer carries send n` | a number found on a wide page is given a page of its own as its evidence, and that page came back without it; the next poll reads it again |
| `corridors: P: PATH: set aside as attested at or below the recorded partner height H, which no update may carry: KEYS` | a partner validator answered `/network/validators` or `/corridor/unit` at or below the height the ledger records (a lagging node); its answer is left out before the evidence is built, and the update goes on the newer answers where they clear the bar. Said once for each validator at each recorded height |
| `corridors: P: the recorded partner set was recorded at epoch E, more than 90 epochs before the ledger's N, and nothing it attests counts (ET-COR-017) until the set is read again ...` | the record outlived its trusting period: the ledger refuses every mirror, forward, refusal, settlement and unit update on it, so the service offers and builds none of them and reads the set again, which more than two thirds of the recorded power must attest. Said once while it stays. It means the confirmation did not land in the 45 epochs before; if the recorded validators cannot attest, a repointing to the same chain id re-anchors the record |
| `corridors: P: the recorded set was recorded at epoch E, and no answer of more than two thirds of its power could be gathered to read it again ...` | the record is past half its trusting period and the partner's validators could not be gathered to attest the set again (a node of the partner down, or validators of the record that left): the record lapses in the epochs the line names unless they come back |
| `corridors: P: /network/validators: the partner's set changed and the recorded validators who attested it hold no more than a third of its power ...` | the ledger would refuse the update (`ET-COR-010`): the partner replaced too much of its power at once for the record to follow, and a repointing re-anchors it |
| `corridors: P: DUTY: refused at the ingress: CODE` | a submission refused before it reached the mempool; a crank another validator's node had already queued is no refusal (the service waits on that copy and says nothing) |
| `corridors: P: DUTY: the ledger refused it at commit: CODE (HASH)` | a block carried it and the ledger refused it. `ET-COR-003` (or `ET-COR-010` for a set update, `ET-COR-013` for a unit update) after another validator's node committed the same duty first is normal where several validators run the service |
| `corridors: P: send n cannot be mirrored here ...; refusing it at once` | the beneficiary cannot be paid here (see above): no entry is offered, and the refusal is submitted without the wait |
| `corridors: P: PATH: absent where it answered; failed elsewhere: ...` | some of the partner's URLs have no such record and others failed; said once for the path, the failing URLs named |
| `corridors: P: send n: the pending pool did not take the mirror: ...` | the entry could not be opened |
| `corridors: P: the corridor's duties panicked (WHY); its loop starts again in Ns` | a duty met something it was not written for, a defect to report with the line; the corridor's loop is started again after a rest that doubles from one second to five minutes, and the other corridors' loops are not touched |
| `corridors: P: send n is not forwarded: the ledger refused it AT: CODE WHY; tried again every 60s until its wait is over, then refused` | a send routed on through this ledger that a later block may yet carry: `ET-COR-015` (no open corridor here forwarding to the route's next chain), `ET-COR-002` (the inbound row cannot fund it), `ET-COR-012` (its stale forwards on the onward corridor are at the cap), an `ET-BND` code (it cannot pay its bond). A run of them is a hub whose dial needs a vote, or whose inbound row needs this community's members to stand behind it; the send is refused once its wait ends |
| `corridors: P: PATH: a route search: ...` | a partner's `/corridors/<D>` did not assemble into an answer attested by more than a third of its recorded set; that partner is left out of `/corridor/route` until a read clears |
| `corridors: a duty task failed: ...` | a poll's task failed; the next poll tries again |

Nothing is logged where the partner's line ends before the numbers the ledger
waits on (it answers an empty page): that is normal, and so is a 404 to a key
the partner's record does not name yet, which reads the same as a partner that
has not opened its side. The codes are the rulebook's (`ET-COR-001` to
`ET-COR-016`).
Each corridor is polled in a loop of its own, so a partner that answers slowly
holds up no other; the service's reads follow no redirect (a `3xx` is a fault)
and give up after three seconds. The partner's record of our sends is read by
the page, over the runs of our numbers in flight, at most 8 pages a poll, and
one settlement settles every send its page names mirrored or refused. The
partner's line is read by the page: the window's unhandled numbers in runs
(numbers parted by fewer than four handled ones are one run), each run a page
from its first number, at most 32 pages a poll, the runs taken from a cursor
that goes round them; a poll opens at most 256 entries, submits at most 8
refusals, each a page refusing every due number on it, and at most 64
forwards, a forward refused at commit for a reason a later block may mend
tried again after a minute. A number to mirror or forward found on a page of
at most eight sends carries that page as its evidence, and one found on a
wider page a page of its own (`from=n&limit=1`), so in a flood an envelope and
an entry carry the one row they are about. The pool holds at
most a window of entries a corridor, outside its own bound. The evidence it
submits is the smallest set of attestations that clears the quorum, strongest
validators first, a set or a unit update's built only from the answers past
the recorded height, and a corridor crank's attestations count against the
block's signature budget with the signatures: a refusal, a settlement, a
forward or an update that is stale, or whose evidence does not verify, is
refused at the ingress without a token (a page crank screened by its range:
one number on it not yet handled, or one send of ours in flight; a refusal by
whether a number on its page is due, and a forward by whether the page gives
its send a route), and so is a mirror whose evidence does not verify, its
signatures checked off the lock; each kind of crank, the forward among them,
has a bucket of its own per partner. A crank a block refused is turned away as
a duplicate for 60 blocks after (`REFUSED_CRANK_BLOCKS`), so one body is not
admitted again under a fresh nonce at every block.
A refusal leaves no record past its place in the window (it marks the number
refused while the number is ahead of `next_mirror`, and the mark goes as the
watermark passes it, because a refused send costs the partner's members
nothing), so a number below `next_mirror` with no record is served as
`refused`, and so is one ahead of it marked refused; a mirrored record ahead of
the watermark is kept whatever its age, and below it the mirrored numbers are
kept as runs split by the refused ones. **A send of ours nobody
settles within 365 calendar days of its day is lost to its sender** at the
boundary (served `lost`, refunded to nobody, the row keeping what it was paid,
a settlement after it refused), and a run of mirrored numbers here is kept two
retentions after its newest mirror, so a partner's settlement as late as it may
come reads `mirrored`, never `refused`. A send's record is its purchase's own
row, kept as any row is; the corridor keeps only the sends in flight, and the
sweep never prunes a row whose send is in flight. **The partner refuses a lost send at once and its line moves
on**, so a send nobody there signed does not hold its place in the window for
ever;
a number of ours no longer in flight, settled or given up, is served `lost` to
the partner's validators on a page (and to nobody else), with nothing beside
it. The same
holds the other way: a partner's send it serves as `lost` is refused here at
once, without the wait, and a mirror of it is refused (`ET-COR-005`). Run the service without a gap all the same: a refund waits on
it. A halted partner mirrors, refuses and settles nothing, so the sends to it
wait, and a ledger of ours that halted longer than the wait refuses at once, on
resuming, the sends older than it (section 10 is the clock; the wait and the
retention count calendar days).

**Closing.** `CloseCorridor` is a two-thirds vote. **Closing sweeps the row's
negative debt to the reserve and settles the row's loss when it is taken.** It
is refused at the enacting assent
(`ET-COR-009`) only while the row holds a bond, which releases on its own. A
send still in flight does not refuse it: a partner gone for good would keep the
corridor open for ever, so the enactment marks every send in flight lost
(served `lost`, refunded to nobody, refused at once by the partner), and a
settlement of one is refused. `GET
/proposals` serves the count on the vote (`sends_in_flight`), and the wallet's
card says how many payments would be lost, so it is read before it is assented.
The row's negative debt goes to the reserve (`State::recovered`), as a refund to
a sender that left does: nobody signs for the row, so nobody could spend it.
**A row that owes nothing exits, the corridor stays in the registry as closed,
and that chain id is not opened again by any vote**: a closed corridor is final
for its partner, and takes no send, mirror, forward, refusal, set or unit
update, rate or forwarding vote, or repointing; a forward of ours in flight on
it is lost with the other sends and reads `refused` to the partner it came
from. **A row that owes stays `Active`, and every live debt it
owes falls due at the close**: the next boundary marks each a default, the part
the community covered substituted onto the arcs that carried it, the seed
members who backed the row, and the rest an IOU owed to the member the row
bought from, in default. The deficit a dead partner leaves is carried at once by
whoever stood behind it, the opposite of an extension, voted by the seed members
who carry it. The boundary exits the row the day it owes nothing; one whose
defaults nobody pays stays as their record. Close the other side separately.

**Repointing after a partner's recovery.** A partner re-founded under a new
chain id (section 11 is how) publishes its new network code with the new id and
set fingerprint. `RepointCorridor` moves the corridor, with its row, its sends
and its window, to the new id and reads the set the vote carries (the same
two-thirds vote, the same out-of-band check against what the partner
publishes) and the unit read there, a unit that moved dividing the rate as a
unit update would, and sets the forwarding dial as the vote carries it; a send
of ours still in flight is settled on the recovered
chain's word, and the lost chain's evidence no longer counts. Then rename the key in
`[corridors.partners]` to the new id, point it at the recovered nodes, and
restart. A repointing names a chain id no other corridor has and that is not
this chain's (`ET-COR-008` otherwise). If this ledger is the one re-founded, the
partner repoints its corridor to our new id. **The figures a repointing (or an
opening) carries are the voters' to check, and the state checks little of
them**: `partner_unit` only above zero and the rate it leaves inside a `u64`, so
a repointing can move the rate by any factor, and `partner_height` not at all,
so a `partner_height` of 2^64 − 1 pins the set and the unit until another
repointing, every update having to be newer, and the record then lapses at its
trusting period. That is no power beyond the
two-thirds class's, which can close the corridor; read both against the
partner's own `/corridor/unit` and `/network/validators` before assenting.

**A partner whose set moved past what the record follows.** The service submits
a set update when the partner's `/network/validators` differs from the record
and keys holding more than two thirds of the RECORDED power attested it, the
smallest height among them past the recorded one; `partner_height` and
`fingerprint` on `/corridors` show how far
the record is. A partner that replaces more than a third of the power it
had when we last recorded it, under the same chain id and before the record
caught up, leaves keys holding less than two thirds of the record attesting its
view, and the log says `refused` on `/network/validators`. **A repointing to
the same chain id re-anchors the set**: the two-thirds vote names the id the
corridor already has, with the set, the unit and the height read from the
partner as for any repointing, and the corridor keeps its row, its sends and its
window and reads the new set, unit and height; the next set update and the
next unit update are measured against them. (A
repointing to another id moves the corridor there, as above.) Before a
validator-power change that takes more than a third of what a partner's
corridors record, its operators check `/corridors` on their partners, and move
in steps; a closed corridor is final (a set update and a repointing are
refused on it), so a re-anchoring comes before a close. A set update reads the set
again, and the set already recorded is the common case: see the trusting period
below.

**The trusting period.** The ledger counts the recorded keys' attestations for
90 epochs (`CORRIDOR_TRUST_EPOCHS`) from the epoch the set was recorded or last
read again (`recorded_epoch` on `/corridors`): the opening, a repointing and
every set update write it. Past that, a mirror, a forward, a refusal, a
settlement and a unit update are refused `ET-COR-017` whatever the keys attested,
so keys a partner rotated away from or lost stop counting once nobody has read
the set again; a set update still lands on a stale record, and renews it. **The
service renews the record on its own**: once it is older than 45 epochs and
the partner's `/network/validators` is the set recorded at a higher height,
attested by more than two thirds of the recorded power, it submits the same
`CorridorSetUpdate` (the set unchanged moves `partner_height` and
`recorded_epoch` and nothing else). A node's ingress refuses a same-set update
from anybody before then (`ET-COR-010`): the partner's attestations are
public, and a renewal at every partner height would be a free write a block.
An epoch is a day the chain ran, so a halt does not age a record by its days.
Watch `recorded_epoch` against the ledger's epoch on each corridor, and the
`ET-COR-017` line above: a corridor whose partner cannot attest its own set is
re-anchored by the two-thirds repointing to the same chain id, with the set
read from the partner.

`crates/node/tests/malachite_corridor.rs` walks the opening, a payment to a
member and to a stranger, and two refusals refunded, over two real chains of
one validator each (consensus 28400–28401, clients 7491–7492, metrics
29996–29997). `crates/node/tests/malachite_corridor_many.rs` walks a partner of
three validators, one serving another body (`EDET_CORRIDOR_LIE`) and one
attesting four blocks below its head (`EDET_ATTEST_LAG_BLOCKS`): evidence pooled
across heights with the liar never pooled, a declined mirror refused after the
wait, a rotation followed, a rate of two and a re-denomination followed, and the
sealed reads (consensus 28410–28413, clients 7493–7496, metrics 29985–29988).
Both overrides are the harness's; a release build refuses them on a real chain
(section 1). `crates/node/tests/malachite_corridor_flood.rs` walks a flood of
sends from many senders of one chain to the other, several to beneficiaries who
never sign: the live beneficiaries mirrored out of order around the silent
ones, and the silent ones refused and refunded after their waits, the line
never stalling (consensus 28420–28421, clients 7497–7498, metrics
29983–29984). `crates/node/tests/malachite_corridor_hop.rs` walks three chains,
the middle one a hub whose corridor to the third forwards: a payment from the
first to a member of the third forwarded, mirrored there and settled back as
mirrored, and a refused one walked back to its sender (consensus 28430–28432,
clients 7511–7513, metrics 29980–29982).
`crates/node/tests/malachite_metrics.rs` starts one validator with `--metrics`
and reads the page, the engine's gauges and the node's, finds nothing
listening without the flag, and refuses a
`--metrics-port` that is no port (consensus 28650–28652, metrics 29950–29952).

## 13. A rig on one machine

Several chains on one host, to walk a wallet, a phone and corridors before a
founding. Each chain is four validators of power 1, founded as in section 1 on
loopback: a chain of its own id needs every consensus key proved (`malachite
prove`); `genesis init --dev` founds a harness chain (`edet-dev`), unsealed,
honouring the `EDET_*` overrides. Give each chain its own bases (consensus
`26500+10c+i`, client `7001+10c+i`, metrics `29500+10c+i` for chain `c`),
and start each validator with

```sh
BIN malachite --home DIR --client-port PORT --client-peers URLS \
  --cors-port WALLETPORTS --bind-all >> LOG 2>&1
```

A harness chain may run the release binary; a chain of its own id lets its
clock move only on a debug build. Serve the wallet static from `ui/wallet/dist`
(`npm run build`), one `python3 -m http.server WALLETPORT` a wallet, opened at
`http://localhost:WALLETPORT`, never `127.0.0.1` (the origin is part of the
wire). Every wallet on one host reads from one loopback source and shares its
read budget, so a wallet's "the node did not answer" is a 429: retry; a relay
in front of the clients reads from a loopback address of its own (127.0.0.2,
127.0.0.3) so it does not share it. A phone takes the debug APK over USB (`just
android-apk`, `ANDROID_SERIAL=SERIAL just android-install`, which keeps the
wallet's data) and reaches the clients across the LAN (`--bind-all`); its
WebView is driven with `adb forward tcp:9222
localabstract:webview_devtools_remote_PID`. A new protocol stamp is either
crossed (section 8) or re-founded; a re-founding with the same founders and
consensus keys keeps every fingerprint, so a wallet's declared network code
still holds. A corridor between two rig chains is opened as section 12 says.

## 14. The Node screen

The desktop client on Linux shows a node run on the same computer as the
service of section 2. Settings → Node on this computer names the unit, a
system service or one of the operator's account (`systemctl --user`); the
drawer then lists Node after Network, and keeps it while the node is stopped.
Setting up founds nothing and writes nothing in the node: the client keeps the
unit's name and scope in its own configuration directory (`node.json`), and
refuses a unit systemd does not know (`LoadState` not `loaded`), one whose
`ExecStart` is not `... malachite` followed by options, names no `--home` or
no `--client-port`, or whose home is no directory the account can see. Remove
asks first and forgets the unit; the node and its service are left as they
are. A browser, a phone, macOS and Windows show neither the entry nor the
section.

**What it reads**, every five seconds while the section is open, and nothing
else:

- `systemctl [--user] show --timestamp=unix UNIT`: `LoadState`,
  `ActiveState`, `SubState`, `MainPID`, the main process's start and exit
  times and how it ended, `Result`, `ExecStart`. The home, the client port,
  the metrics port and a `--halt-at` are read off `ExecStart` at every
  reading, as the node reads its arguments (`--home DIR --index I` is
  `DIR/I`); the metrics port is `--metrics-port`, else the port of `[metrics]
  listen_addr` in `DIR/config/config.toml`, and there is one only where
  `--metrics` or `enabled = true` serves it. systemd prints the arguments
  unquoted, so a home whose path holds a space is read wrong, and refused at
  set-up.
- `GET /health` on `127.0.0.1:CLIENTPORT` and `GET /metrics` on
  `127.0.0.1:METRICSPORT`, whatever address the node binds.
- `DIR/status.json` (`height`, `chain_id`, and when it was written) and
  `DIR/edet-store/protocol`. A home the desktop account cannot read leaves
  them out: the height then comes from the metrics page, and the time of the
  last block from the client seeing the height move.
- `journalctl [--user] -u UNIT`: the last 5,000 lines for the halts, every
  thirty seconds (the latest 20 lines holding `HALT:`, `panicked at` or the
  error the process exits with, `Error: ...`), and the last
  200 while the log is open. An account outside the `systemd-journal` group
  (or `adm`, `wheel`) reads no system unit's journal: the screen shows
  journalctl's own words instead of a log.

**What it says**, and from what:

| Status | Read from |
|---|---|
| Committing blocks | `/health` answers `ok`, and the last block came 15 s ago or less |
| No block for N seconds | `/health` answers `ok`, and `status.json` was last written N > 15 seconds ago (without the file: since the client saw the height move to the current one, or, before it has, for as long as it has watched that height). A stall, a node waiting for blocks from peers, a node stranded past the peers' margin (section 6): the screen says the time, not the cause |
| Running | `/health` answers `ok` and no time for its last block is known yet (whether it commits shows with its next block); or it answers neither `ok` nor 503; or the unit's command is no longer one the client reads |
| Halted at block H | `/health` answers 503: its `halted_at_height`, and its `error` and `reason` as the node wrote them; or `edet_ledger_halted 1` |
| Starting | the process runs and `/health` does not answer: the client port opens once the store is opened and audited, a few seconds on a large ledger (section 15) |
| Stopped | `ActiveState` `inactive` or `failed`, with how the main process ended: SIGTERM or SIGINT (a stop); exit 0 (`--halt-at`: "stopped at block H" where `status.json` reads H; with no record of how it ended, "its last block is H"); an exit status (the halts that exit, section 2's table); another signal; or no record, where systemd has none (a unit nothing wants, one not enabled, is unloaded once inactive, and its last run with it). `failed` adds that systemd does not start it again by itself |
| Restarting | `activating` and `auto-restart`: `Restart=on-failure` waiting out `RestartSec` |
| Stopping | `deactivating` |

Beside the status: the block height (`status.json`, else
`edet_ledger_height`), blocks a second over the last minute of readings,
`malachitebft_core_consensus_connected_peers`, `edet_process_resident_bytes`,
and the consensus round where it is above 0; without a metrics page, peers and
memory are left out and the screen says `--metrics` is off. Behind: where
`status.json`'s `chain_id` is the chain the wallet signs for, the gap to the
highest height the wallet's declared nodes answer, from 10 blocks; and where
every declared node that answers names the lowest height it still holds
(`/network`'s `history_floor`) and each is past the block after this node's
height, that none of them holds it, so the node cannot catch up by itself and
takes section 6's carried state. A declared node that names no floor may
still hold the block, and the screen then says nothing of it.

**Start and Stop** run `systemctl [--user] start|stop UNIT` and
nothing else. A system unit asks for an administrator's password through the
desktop's polkit agent; a refusal is shown in systemd's words. Stop asks
first, and is SIGTERM: the node keeps no shutdown handler, and the next start
resumes from the WAL and the snapshot as after any exit. A unit failed on
`StartLimitBurst` refuses Start until its interval has passed or `systemctl
reset-failed UNIT`.

**An upgrade.** The screen shows the home's protocol stamp, the `--halt-at`
the unit's command carries, "stopped at block H" once the node stopped there
by itself, and section 8's steps with this home's `upgrade` command. It edits
no unit and runs no `upgrade`: adding and removing `--halt-at` is the unit's
(`systemctl edit UNIT`), and comparing the commitment is between operators.

## 15. Validators on one local network

With every validator of a community on one local network, an internet outage
changes nothing for the phones on that network: the validators order blocks
among themselves and the phones read, buy and sell through them as before.
What crosses the internet waits: a corridor to a partner across it (section
12), and a phone off the network. A validator cut off from its time server
runs on its own clock, which drifts far less in a day than the 600 s a vote
allows (section 10); a time server on the network holds the set together
through a longer outage. The set is founded and run as sections 1 and 2 say;
this section is what differs, and what a set split between the network and
the internet needs.

**Size the network's side for the outage.** A commit needs more than two
thirds of the power, and a release build founds no real chain with fewer than
four validators with power (section 1). Four equal validators on the network
commit with one of them down and stop at two. In a set split between the
network and the internet, the network's side commits through an outage only
where it holds more than two thirds of the power by itself, its own validators
that are down counted against it: of four equal validators, three on the
network carry the outage while all three run; of seven, five while all five
run, six with one of them down. Short of that the side under two thirds
stalls, and where neither side holds more than two thirds the whole chain
does, until the link is back (the stall, below). The validators the network
cannot reach cost it one round at each of their turns (section 1): measured
on one desktop with four validators of power 1, a chain with one of them
stopped committed about one block every two seconds instead of one a second,
each of its turns waiting out the 3 s propose timeout.

**Addresses.** `init` takes a literal listen address, the network's
(`--listen /ip4/192.168.1.11/tcp/26600`) or every interface's
(`/ip4/0.0.0.0/tcp/26600`), and `--peers` names every other validator at the
address this one reaches it by, ending in the peer id `keygen` printed for it
(`/ip4/192.168.1.12/tcp/26600/p2p/PEERID,...`). `init` refuses an entry with
no address or no peer id, and a peer id no genesis validator derives to (a
validator seated later is `add-peer`'s, section 9). Discovery is off, and a
start with it turned on is refused: the set is what `config.toml` names.
**Name the peers by literal addresses**: a name is read once, at boot, and one
that does not resolve refuses the boot (section 2), so a peer named through a
resolver the outage cuts off keeps a validator from restarting until the link
is back. `config.toml` is each node's own: two validators may list a third at
different addresses, each the one it reaches it by.

**Who dials whom.** A pair of validators keeps one connection, dialed by the
lower peer id; the higher only accepts it. The order follows the two
consensus key files, so a host given a new one (section 7) may change sides
in any of its pairs. At boot a node names each peer that dials it, `peer ...
dials this node and is not dialed: a pair keeps one connection, dialed by the
lower peer id`; the validator with the highest id prints it for every peer
and dials none. On each host:

```sh
grep 'dials this node and is not dialed' LOG    # the peers that dial it
ss -tn state established '( sport = :26600 )'   # connected, as they arrive
ss -tn state established '( dport = :26600 )'   # the peers it dialed
```

With every pair connected the two `ss` lists hold the set less one between
them, the number `malachitebft_core_consensus_connected_peers` gives
(section 2).

**Firewall.** The consensus port admits the validators alone (section 1),
each allowed by the address its connections arrive from. That is the address
of the interface the dialer's route leaves by, which its kernel picks, not
necessarily the one it listens on: on a host with two interfaces (two
networks, or a network and a tunnel) a peer arrives from the one routed
toward this host. `ss -tn state established '( sport = :26600 )'` on the
dialed host shows each peer as it arrives; a dialer whose address the
firewall does not allow leaves its pair without a connection, and that line
is missing there.

**A set split between the network and the internet.** A host behind a router
dials out, but nothing dials it unless the router forwards its port: the
transport has no relay, hole punching or port mapping. In every pair the
lower peer id must reach the higher's address. A validator behind the router
with no forward keeps only the pairs it dials, and still takes part,
consensus messages being relayed between connected peers; but the validator
with the highest id dials nobody, and unreachable it has no connection at all
and counts as down. Do not rely on the ids falling the right way: a new key
file turns a pair around. Give every pair an address its dialer reaches, kept
to the validators by the firewall, in one of two ways:

- forward the consensus port on the router to the host, a port of its own for
  each validator behind it, and list that validator on the validators outside
  at the router's public address and that port
  (`/ip4/203.0.113.20/tcp/26601/p2p/PEERID`); the host allows the outside
  validators' addresses, and each outside validator allows the router's
  public address, which every validator behind that router arrives from;
- or run an overlay tunnel between them (WireGuard is one) and list each
  validator whose pair crosses the internet at its address on the tunnel; the
  validators on one network keep listing each other at their addresses on it,
  so their pairs do not depend on the tunnel through the outage.

**More than five validators behind one public address** are more than another
validator admits from it: `max_connections_per_ip`, five, counts the
connections a node is dialed by, per source address, and the validator they
dial refuses the rest. Its boot says so (`WARN: N of the peers listed in
config.toml are at ADDRESS`, section 1), and the cap is raised in its
`config.toml`, under `[consensus.p2p.discovery]`.

**The gossip.** `--client-peers` lists each other validator as section 1 says:
through its TLS proxy (`https://`), or in plain `http://` across a network the
validators alone reach, since the gossip carries every transaction in the
clear. A local network the members' phones share is not one: give the
validators a network of their own for it (a second interface, a VLAN, the
tunnel), or put each validator's proxy on the local network. Name each peer
on the network by an address there: a URL that needs the internet fails
through the outage (`gossip to URL: ...`, section 2).

**The phones on the network** reach a validator's client port at its address
there, in one of two ways. Through the validator's TLS proxy (section 1),
listening on the network as well, under a name the phones resolve without the
internet. Or, with no proxy, `--bind-all`: the client port listens on every
IPv4 interface in plain HTTP (the node says so at start, `WARNING: --bind-all
puts the whole client API on every interface`); a member's reads and
submissions travel sealed, and the anonymous reads and the credential headers
cross the network in the clear. Never both on one node: `--bind-all` is never
run behind a proxy nor with `--trust-forwarded-for` (section 1), so a
validator whose proxy serves the internet serves the network's phones through
it too. The operators publish a network code naming those URLs
(`edet://network?c=ID&n=URL&n=URL&v=FINGERPRINT`, at most eight, `http://` or
`https://`), which each member scans in Settings (section 11, step 7). A
wallet believes a figure only where validators holding more than a third of
the power signed it, each counted once whichever URL it answered at, so the
code names validators on the network holding more than a third, at their
addresses there, beside their public URLs where they have them. Reads go to
the first named node that answers, and move on by themselves when it falls
silent.

**What a stall looks like.** A set short of two thirds of the power is
stalled, not halted: no node halts, so `/health` answers `ok`,
`edet_ledger_halted` stays 0 and the views answer at the last height; only the
height stands.
`status.json` is not rewritten, `edet_ledger_height` is flat,
`edet_ledger_tip_age_seconds` climbs past the second or so a running chain
keeps it at (section 2's alerts), `malachitebft_core_consensus_connected_peers`
is below the set less one, and the Node screen counts `No block for N
seconds` (section 14). The phones that reach a node of it are not offline: a
wallet is offline only when no node it declares answers, so it reads the last
block's figures, and nothing it submits is ordered until the chain resumes.
The chain resumes by itself once validators holding more than two thirds of
the power reach each other again: the dialing side of each pair dials again
as the link comes back, and a stopped chain is paused, not aged (section 1).
A height still frozen with no connection on the consensus port is section 2's
restart.

**Catching up.** A validator that was away, or on the side that stalled once
the link is back, takes the blocks it missed from its peers by sync, and
proposes the heights it leads on the way without the empty block's second:
measured on one desktop with four validators of power 1 and a small ledger,
while the other three committed one every two seconds, a fresh validator took
6,770 blocks inside 20 seconds, at least 338 a second. A day away on an idle
four-validator chain is about 47,000 blocks, minutes at that rate on such a
ledger; a large one writes a snapshot every 128 blocks on the way (below). At
the tip the chain keeps its block a second. The peers serve only the blocks
they still hold, at least the last `--prune-margin-blocks` (section 6). **The margin is a count of blocks**: a
day at a block a second, nearly two days while one of four is down and the
chain commits one every two seconds, and less on a busy chain, whose blocks
with transactions are not paced.

**Past the margin** the node is stranded: every peer's
`edet_ledger_history_floor` (`/network`'s `history_floor`) is past the block
after its height, and the Node screen says it cannot catch up by itself
(section 14). Beside that, what stands still: `status.json` and
`edet_ledger_height` stay put, `/health` answers `ok`, the log repeats `SYNC
REQUIRED: Falling behind` at its peers' statuses (a node still syncing writes
it too, its height moving), and `malachitebft_sync_value_requests_sent_total`
does not rise, since no peer holds what it would ask for. The way back is
section 6's: `export-snapshot` on a peer, the file carried, `import-snapshot`
with this node stopped, then start.

**Start-up at size.** A start reads the snapshot and audits the whole state
before the client port opens and before the node votes: a walk of every row,
the pool's routes checked as a flow, and no max-flow, since the stored flow of
the drawn credit is the audit's witness. Measured on one desktop, one
validator, a generated ledger of 500,000 accounts and four million stakes,
from start to the first `/health`: about two seconds, whether a hundred or
all 5,000 seed members carried covered credit. The node answers nothing
meanwhile (the Node screen says Starting, section 14) and counts as down. So
restart one validator at a time, the next once the last commits again, never
two of four; an upgrade (section 8) stops every validator at once, and the
chain stands until validators holding more than two thirds of the power have
started again. `import-snapshot` audits the state the same way, about three
seconds at that size, and the start after it about two more.

**Memory and disk at size**, on that desktop and ledger: the resident set
(`edet_process_resident_bytes`) about 0.75 GiB just opened and 0.8 GiB
serving reads, which share one copy of the ledger beside it (the copy shares
the ledger's maps chunk by chunk, and every member and contract row, until a
block writes one), and, with a write in every block, about 0.9 GiB, peaking
near 1.1 GiB between the 30 s trims (section 2). The store holds two
snapshots (section 2) and the margin's blocks; a
snapshot of that ledger is about 250 MB, written every 128 blocks: some 170 GB
a day at a block a second, arithmetic from that size, against which the disk's
write endurance is planned (`edet_store_written_bytes_total{file="snapshot"}` reads your own).
Those figures come from one shared desktop, its stores on a RAM disk, a ledger
generated rather than grown by trades, and one validator committing alone: an
order of magnitude to choose a machine by, not a promise of any.

What reads each of the above, the metrics with `--metrics` (section 2):

```sh
cat DIR/status.json                       # the height moves: it commits
curl -s http://127.0.0.1:7001/health      # ok: not halted, committing or not
curl -s http://127.0.0.1:P/metrics | grep -E \
  '^(edet_(ledger_|process_resident|store_written)|malachitebft_(core_consensus_connected_peers|sync_value_requests_sent))'
grep 'SYNC REQUIRED: Falling behind' LOG | tail -n 3   # behind its peers
du -sh DIR/edet-store; df -h DIR
```
