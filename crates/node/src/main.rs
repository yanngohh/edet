//! edet-node CLI.
//!
//!   edet-node demo                     three-replica agreement demo (default)
//!   edet-node dev-phrases [--members M]
//!                                      print the founders' recovery phrases
//!   edet-node malachite testnet --home DIR --nodes N
//!                                      write N loopback node homes under DIR/0, DIR/1, ...
//!                                      (needs `malachite`)
//!   edet-node malachite seed-tx --home DIR --nodes N [--debtor D --creditor C --amount A]
//!                                      write a signed demo tx (default debtor 0, creditor 1,
//!                                      amount 10) as every node's seed_tx.json (after `testnet`)
//!                                      — the cluster-agreement test/harness's "submit a
//!                                      transaction" step (needs `malachite`)
//!   edet-node malachite --home DIR [--index I]
//!              [--client-port P] [--client-peers URL,URL,...] [--cors-port PORT,...]
//!              [--bind-all] [--trust-forwarded-for]
//!              [--ipv6-source-prefix 48..64] [--ipv6-coarse-factor 2..256]
//!              [--client-max-connections N] [--client-max-per-source N]
//!              [--client-header-timeout S]
//!              [--client-request-timeout S] [--client-body-timeout S]
//!              [--client-idle-timeout S]
//!              [--dry-run-permits N] [--metrics [--metrics-port P]]
//!              [--allow-unsigned] [--prune-margin-blocks N] [--halt-at H]
//!                                      run one such node (DIR/I if --index given, else DIR itself).
//!                                      --halt-at H commits height H, writes a snapshot at it and
//!                                      stops, starting no further height: the first step of a
//!                                      coordinated upgrade (doc/runbook.md). A home stamped with
//!                                      another protocol than this build's, or with none, is
//!                                      refused at boot and told to run `upgrade`.
//!                                      --metrics serves the engine's Prometheus page at
//!                                      http://127.0.0.1:P/metrics (P is --metrics-port, else the
//!                                      port config.toml carries): anonymous, loopback only, off
//!                                      without the flag
//!                                      With --client-port it ALSO serves the browser-client HTTP
//!                                      API (reads/submit/pending) against the very state
//!                                      Malachite commits, and gossips submitted transactions to
//!                                      --client-peers over their /p2p/, each post signed with the
//!                                      consensus key the ledger names for this node and admitted
//!                                      only from a key of the set; a node the set does not name
//!                                      relays to their /tx and /pending routes instead. A start
//!                                      naming --cluster-token is refused: no token admits
//!                                      anything (needs `malachite`).
//!                                      A /dns*/ persistent peer in config.toml is resolved ONCE
//!                                      here, by the system resolver, and rewritten to a literal
//!                                      before the transport sees it — so a DNS change needs a
//!                                      restart, and discovery, a /dnsaddr/ peer, a name in the
//!                                      listen address and a name that does not resolve all refuse
//!                                      to boot. Every peer ends in /p2p/<peer id>, and the node
//!                                      dials only the peers whose id is greater than its own: a
//!                                      pair keeps one connection, dialed by the lower id
//!   edet-node malachite export-snapshot --home DIR --out FILE
//!   edet-node malachite import-snapshot --home DIR --from FILE
//!                                      carry a state between nodes when the WAL cannot bridge
//!                                      the gap. A validator down longer than the shortest
//!                                      peer's --prune-margin-blocks is below every peer's
//!                                      history floor and value sync has nothing to serve it;
//!                                      an operator exports from a healthy node and imports
//!                                      here. The file is the last snapshot and every block
//!                                      above it the store holds with its certificate, under
//!                                      the protocol the home is stamped with; the import
//!                                      replays it and checks the state is a legal state of
//!                                      THIS chain that every certified block in it extends,
//!                                      and installs the state after the last. Where the file
//!                                      came from is the operator's to vouch for; a file under
//!                                      another protocol is refused by name (needs `malachite`)
//!   edet-node malachite upgrade --home DIR
//!                                      the second step of a coordinated upgrade, run with the NEW
//!                                      build on a home every validator stopped at one height
//!                                      (--halt-at): opens the store as a start would, writes a
//!                                      snapshot at its tip and stamps the home with this build's
//!                                      protocol (edet-store/protocol), which `init`, `testnet` and
//!                                      `import-snapshot` write too (needs `malachite`)
//!   edet-node malachite export-undecided --home SRC --out FILE
//!   edet-node malachite adopt-undecided --home DIR [--from FILE]
//!                                      carry a value the set locked to a validator that cannot
//!                                      vote for it (doc/runbook.md, "Clocks"). The export reads,
//!                                      beside SRC's running node, a COPY of its consensus log and
//!                                      its undecided cache, and writes each value it holds for the
//!                                      height it is deciding that more than two thirds of the power
//!                                      prevoted (or precommitted): the block and the signed votes,
//!                                      with the protocol and the chain id. The adoption, on a
//!                                      stopped home, refuses a file of another protocol or chain,
//!                                      one for a height the home has committed or is behind, a
//!                                      block that is not its canonical encoding, carries an amount
//!                                      that is not a number or fails this node's screen but for its
//!                                      age, and votes that are no polka of the set its own ledger
//!                                      names for the height; it writes what passes, beside the
//!                                      home's own blocks, to edet-store/undecided.bin, and prints
//!                                      each value, its round and the power behind it. Without
//!                                      --from it reads DIR's own consensus log (needs `malachite`)
//!   edet-node malachite log-aside --home DIR --peer URL[,URL...]
//!                                      move a stopped validator's failed consensus log aside, to
//!                                      wal/consensus.wal.at-H (H its tip plus one), once
//!                                      validators holding more than a third of the power attest,
//!                                      on /head asked with a fresh nonce, a head at or past H: an
//!                                      honest one has committed H, and the node takes it by sync.
//!                                      Counts each validator of the set its ledger names for H
//!                                      once, never its own key or a key the set does not hold;
//!                                      refuses a held home and an existing .at-H, deletes nothing,
//!                                      and prints what each peer attested (needs `malachite`)
//!   edet-node malachite keygen --out FILE [--prove --chain-id ID (--member ADDR | --member-key HEX)]
//!                                      mint this operator's consensus key at mode 0600 and print
//!                                      its PUBLIC half, which is the CONSENSUSKEYHEX field the
//!                                      genesis author needs, and the peer id peers list you by.
//!                                      Refuses to overwrite. The private half is never printed.
//!                                      --prove also prints the key's proof of possession for the
//!                                      member at ADDR (as the wallet shows it), or for the founder
//!                                      whose genesis member key is HEX, on chain ID: the PROOFHEX
//!                                      of a --validator entry, or the hex a running chain's
//!                                      registration (SetConsensusKey) carries beside the key
//!                                      (needs `malachite`)
//!   edet-node malachite prove --key FILE --chain-id ID (--member ADDR | --member-key HEX)
//!                                      print the proof of possession of a consensus key already
//!                                      minted, as `keygen --prove` would have (needs `malachite`)
//!   edet-node malachite init --home DIR --genesis FILE --key FILE
//!              --listen MULTIADDR [--peers MULTIADDR/p2p/PEERID,...] [--moniker NAME]
//!              [--metrics-port P] [--member ID] [--dev]
//!                                      write this operator's node home from a real genesis, their
//!                                      own key and real addresses — the step between
//!                                      `genesis init` and running a validator. Refuses a key the
//!                                      genesis does not name as a consensus key unless --member
//!                                      names the member a validator seated after genesis runs
//!                                      for, a member key on the host, a harness chain id without
//!                                      --dev, a name in the listen address, and a peer without the
//!                                      /p2p/ id keygen printed for it or with one the genesis does
//!                                      not carry; peers may be names (needs `malachite`)
//!   edet-node malachite add-peer --home DIR --peer MULTIADDR/p2p/PEERID
//!                                      add a validator the ledger seated after genesis to a
//!                                      written home; read at the node's next start
//!                                      (needs `malachite`)
//!   edet-node genesis init --chain-id ID --out FILE [--dev]
//!              --validator ADDR:MEMBERKEYHEX:CONSENSUSKEYHEX:POWER:PROOFHEX [--validator ... ]
//!                                      author a real genesis.json (see `edet-node genesis init`'s own documentation):
//!                                      addresses must run 0,1,2,... with no gaps, each pubkey a
//!                                      32-byte Ed25519 key in hex, every consensus key with its
//!                                      proof of possession for that member on chain ID unless
//!                                      --dev (`malachite prove`), no duplicate keys, at least one
//!                                      validator with power > 0, every powered validator also an
//!                                      --seed-member declaring at least the establishment floor
//!                                      (50 at the default v_base), and chain-id must not start with
//!                                      "edet-dev" — nor may any validator use a published dev key —
//!                                      unless --dev is given; --term EPOCHS sets the community's
//!                                      term (shortest maturity, and the unit a listing runs
//!                                      negative debt down in; 14 up to the cover horizon, 30 if
//!                                      absent); a real chain refuses a validator holding a third
//!                                      or more of the voting power (it alone could stop every
//!                                      block and every set change) unless --allow-blocking-power;
//!                                      a seed member declaring half of the seed or more is warned
//!                                      on stderr, never refused
//!                                      (needs `malachite`)
//!   edet-node genesis recover --from BUNDLE --chain-id ID
//!              --validator ADDR:MEMBERKEYHEX:CONSENSUSKEYHEX:POWER[:PROOFHEX] [--validator ... ]
//!              [--day YYYY-MM-DD] [--assent CODE ...] [--assents FILE]
//!              [--allow-blocking-power] [--out FILE]
//!                                      found a NEW chain from a halted chain's last certified
//!                                      state (what `export-snapshot` wrote, replayed and
//!                                      checked), under a new validator set: each entry an
//!                                      existing, established member named by one of its member
//!                                      keys, with the consensus key it votes with (a new one is
//!                                      registered, with its proof of possession for the member
//!                                      on chain ID) and power > 0, at least the chain's
//!                                      min_validators, none at a third of the power unless
//!                                      --allow-blocking-power. The state is copied whole; the
//!                                      chain id (never the old one, never "edet-dev..."), a
//!                                      fresh salt, the set and those keys are the new chain's.
//!                                      --day (today, UTC, if absent) dates it, never before
//!                                      the halt day; a day after today is a warning. Without
//!                                      --out it prints the request code the seed members'
//!                                      wallets sign (its first line, exactly the code), the
//!                                      halt and the standstill, the bar on that day, the new
//!                                      set and the roll, and with assents (--assent CODE, or
//!                                      --assents FILE with one code a line) what they carry.
//!                                      With --out it writes the genesis only where the
//!                                      assents carry more than two thirds of the live roll at the
//!                                      certified height, or more than half once the chain has
//!                                      stood still more than three terms, and every assent
//!                                      verifies; every node re-checks all of it at boot
//!                                      (needs `malachite`)

mod cli;

use cli::{demo, dev_phrases, genesis_cmd, malachite};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("dev-phrases") => dev_phrases(&args[1..]),
        Some("malachite") => malachite(&args[1..]),
        Some("genesis") => genesis_cmd(&args[1..]),
        _ => demo(),
    }
}
