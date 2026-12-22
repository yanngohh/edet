_default:
    @just --list

# --- checks ----------------------------------------------------------------

# Workspace tests, then the feature-gated node code `--workspace` compiles out
test:
    cargo nextest run --workspace
    cargo nextest run -p edet-node --features serve
    cargo nextest run -p edet-node --features malachite --lib

# Build the engine against the pinned Malachite release
engine-check:
    cargo build -p edet-node --features malachite

# The binary a validator runs (release, overflow checks on), then its SHA-256:
# the line an operator compares against the release notes' (built under `nix develop`).
# The binary must not depend on whose machine built it: the checkout and CARGO_HOME
# are remapped to fixed names, RUSTFLAGS is this line's alone (a user's config
# rustflags and rustc wrapper never reach the release), and the target directory
# is the checkout's.
node-release:
    #!/usr/bin/env bash
    set -euo pipefail
    root="{{justfile_directory()}}"
    export CARGO_TARGET_DIR="$root/target"
    export RUSTC_WRAPPER=
    export RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$root=/edet"
    cargo build --release -p edet-node --features malachite --locked
    sha256sum target/release/edet-node

# One binary at a time: each binds fixed loopback ports (consensus 26600+, 26800+, 27000+,
# 28100-28124, 28160-28163, 28170-28177, 28400-28413, 28500-28503, 28600-28603, the adopt
# harness's 28610-28613, the log-aside harness's 28620-28623, 28650-28652, 28911-28932, the HTTP
# harness's admission test's 28940-28942, the WAN harness's 29100-29113, the crash harness's
# 29120-29143, the metrics harness's 29150 and the soak's 29160-29163; client 7401-7471, 7491-7496,
# the HTTP harness's 7541-7544, 7600, the crash harness's 7720-7733, the soak's 7735-7738 and the
# log-aside harness's 7750-7753; the WAN harness's relays 29200-29235 and its
# relay probes' relays and far ends 29240-29339; the corridor harnesses' metrics 29985-29988,
# 29996-29997, the clock harness's 29990-29993, the flood harness's 29930-29933, the
# Byzantine-vote harness's 29946-29949, the adopt harness's 29920-29923 and the log-aside
# harness's 29924-29927 (configured and never bound), the metrics harness's 29950-29952 and 29404,
# the WAN and crash harnesses' 29400-29403 (configured and never bound), the soak's 29410-29413,
# the equivocation harness's consensus 29000-29008 and clients 7700-7701, the weighted harness's
# consensus 29010-29044 with each node on a loopback address of its own (127.0.0.20-127.0.0.26),
# and both their metrics 29050-29066, configured and never bound). Check `ss -ltn` first.
# The engine's integration tests: real processes, gossip, signatures, codec
engine-test: engine-test-1 engine-test-2

# The engine's integration tests, first half: up to the corridors
engine-test-1:
    cargo nextest run -p edet-node --features malachite --test malachite_app
    cargo nextest run -p edet-node --features malachite --test malachite_cluster
    cargo nextest run -p edet-node --features malachite --test malachite_http
    cargo nextest run -p edet-node --features malachite --test malachite_byzantine
    cargo nextest run -p edet-node --features malachite --test malachite_byzantine_vote
    cargo nextest run -p edet-node --features malachite --test malachite_adopt
    cargo nextest run -p edet-node --features malachite --test malachite_log_aside
    cargo nextest run -p edet-node --features malachite --test malachite_federation
    cargo nextest run -p edet-node --features malachite --test malachite_refound
    cargo nextest run -p edet-node --features malachite --test malachite_validators
    cargo nextest run -p edet-node --features malachite --test malachite_disclosure
    cargo nextest run -p edet-node --features malachite --test malachite_flood
    cargo nextest run -p edet-node --features malachite --test malachite_wal
    cargo nextest run -p edet-node --features malachite --test malachite_halt
    cargo nextest run -p edet-node --features malachite --test malachite_poison
    cargo nextest run -p edet-node --features malachite --test malachite_metrics
    cargo nextest run -p edet-node --features malachite --test malachite_corridor
    cargo nextest run -p edet-node --features malachite --test malachite_corridor_many
    cargo nextest run -p edet-node --features malachite --test malachite_corridor_flood
    cargo nextest run -p edet-node --features malachite --test malachite_corridor_hop
    cargo nextest run -p edet-node --features malachite --test malachite_corridor_route

# The engine's integration tests, second half: the ones that run one test at a time
engine-test-2:
    cargo nextest run -p edet-node --features malachite --test malachite_recovery --test-threads=1
    cargo nextest run -p edet-node --features malachite --test malachite_clock --test-threads=1
    cargo nextest run -p edet-node --features malachite --test malachite_upgrade --test-threads=1
    cargo nextest run -p edet-node --features malachite --test malachite_swarm --test-threads=1
    cargo nextest run -p edet-node --features malachite --test malachite_latency --test-threads=1
    cargo nextest run -p edet-node --features malachite --test malachite_equivocation --test-threads=1
    cargo nextest run -p edet-node --features malachite --test malachite_weighted --test-threads=1
    cargo nextest run -p edet-node --features malachite --test malachite_wan --test-threads=1
    cargo nextest run -p edet-node --features malachite --test malachite_crash --test-threads=1

# The engine's integration tests against the RELEASE node: the binary a validator runs
# (`profile.release`, overflow checks on), where `engine-test` runs the debug one. A harness
# spawns `CARGO_BIN_EXE_edet-node`, which follows the profile. Not in `ci`.
#
# A release build refuses every `EDET_*` harness override on a chain that is not the dev chain,
# at boot and by design (`engine_node::refuse_harness_overrides`: "refusing to start"), so the
# harnesses that set one on a chain of their own are left out, each with what it sets:
#   malachite_corridor        EDET_CLOCK_SKEW_SECS on edet-corridor-a and edet-corridor-b
#   malachite_corridor_many   EDET_CORRIDOR_LIE, EDET_ATTEST_LAG_BLOCKS and EDET_CLOCK_SKEW_SECS
#                             on edet-many-a and edet-many-b
#   malachite_corridor_flood  EDET_CLOCK_SKEW_SECS on edet-flood-a and edet-flood-b
#   malachite_corridor_hop    EDET_CLOCK_SKEW_SECS on edet-hop-a, edet-hop-b and edet-hop-c
#   malachite_refound         EDET_SNAPSHOT_INTERVAL and EDET_CLOCK_SKEW_SECS on edet-refound-old
#                             and edet-refound-new
#   malachite_weighted        EDET_EMPTY_BLOCK_MS on edet-weighted-test
# Every test in each sets the override, so the file is the unit. A release build also refuses a real
# chain's genesis `genesis init` would not have written (`engine_node::genesis_state_for`: fewer than
# four validators with power, a floor below four), so one more is left out:
#   malachite_corridor_route  founds edet-route-a to edet-route-e with one validator each
# and the four corridor harnesses above found theirs the same way. Every other harness
# sets its overrides, if any, on `malachite testnet`, whose chain is the dev chain and honours
# them in either build. Ports as `engine-test`'s; one harness at a time.
#
# Every harness runs, whatever an earlier one did, and the table at the end says which passed
# and how long each took; the recipe exits non-zero if any did not.
# The engine's integration tests against the release node (seven harnesses left out, named above)
engine-test-release:
    #!/usr/bin/env bash
    set -uo pipefail
    cargo nextest run --release -p edet-node --features malachite --no-run || exit 1
    harnesses=(
        "malachite_app"
        "malachite_cluster"
        "malachite_http"
        "malachite_byzantine"
        "malachite_byzantine_vote"
        "malachite_adopt"
        "malachite_log_aside"
        "malachite_equivocation --test-threads=1"
        "malachite_federation"
        "malachite_validators"
        "malachite_disclosure"
        "malachite_flood"
        "malachite_wal"
        "malachite_halt"
        "malachite_poison"
        "malachite_metrics"
        "malachite_recovery --test-threads=1"
        "malachite_clock --test-threads=1"
        "malachite_upgrade --test-threads=1"
        "malachite_swarm --test-threads=1"
        "malachite_latency --test-threads=1"
        "malachite_wan --test-threads=1"
        "malachite_crash --test-threads=1"
    )
    rows=()
    failed=0
    for entry in "${harnesses[@]}"; do
        name="${entry%% *}"
        flags="${entry#"$name"}"
        started=$SECONDS
        # shellcheck disable=SC2086
        if cargo nextest run --release -p edet-node --features malachite --test "$name" $flags; then
            result=pass
        else
            result=FAIL
            failed=$((failed + 1))
        fi
        rows+=("$(printf '%-28s %-5s %5ss' "$name" "$result" "$((SECONDS - started))")")
    done
    echo
    echo "--- engine-test-release: the release node against the engine's harnesses ---"
    printf '%s\n' "${rows[@]}"
    echo "${#harnesses[@]} harnesses, $failed failed"
    [ "$failed" -eq 0 ]

# The block interval at 0, 50 and 150 ms of one-way latency (a measurement)
latency:
    cargo nextest run -p edet-node --features malachite --test malachite_latency --run-ignored=only --no-capture --test-threads=1

# Four validators under a steady load for HOURS, a release build (the binary a validator runs):
# every table a node keeps bounded against its cap, a malloc trim between every two readings (the
# node trims its arenas itself every 30 s: no MALLOC_ARENA_MAX is needed in the shell), the
# resident set over the second half of the run, and the store's write amplification, read from
# each validator's metrics page once a minute into a CSV whose path is printed. EDET_SOAK_TX_MS
# is the pause between two transactions; by default the fastest from 500 ms whose bonds hold at
# most half a member's headroom over the run (500 ms for an hour, about 11.5 s for a day, since a
# bond holds until the epoch turns). A measurement and a long one: never in `ci`; the
# box is the user's for as long as it runs. Consensus 29160-29163, client 7735-7738, metrics
# 29410-29413.
# A federation under load for HOURS: its tables, its memory and its store's writes
soak HOURS='1':
    EDET_SOAK_SECS=$(( {{HOURS}} * 3600 )) cargo nextest run --release -p edet-node --features malachite --test malachite_soak --run-ignored=only --no-capture

# Validator 3's power cut forty times under a load: its store and consensus WAL on an ext4 disk
# that `sudo scripts/powercut.sh DIR [MOUNT_OPTIONS]` keeps, started first in another shell (root:
# a device-mapper device over a loop file in DIR, turned at each cut to drop every write while the
# node is stopped and killed, so what the page cache held is lost as in a power cut). The four
# agree, none heard validator 3 vote twice, every store reopens, and a cut lost a write nobody had
# synced. A start the engine refuses on its own consensus log is met with `log-aside` (runbook
# section 4) and fails the run at the end: Malachite reads a zeroed tail as entries, so this is
# red until upstream cuts one. Never in `ci`. Consensus 29170-29173, client 7760-7763, metrics
# 29180-29183.
# Power cuts on one validator's disk (needs `sudo scripts/powercut.sh DIR` running)
powercut DIR='target/powercut':
    EDET_POWERCUT_DIR={{absolute_path(DIR)}} cargo nextest run -p edet-node --features malachite --test malachite_powercut --run-ignored=only --no-capture --test-threads=1

# The node's `fuzzing` wrappers are linted with the engine on, and the fuzz crate without
# `libfuzzer`: nothing here links the fuzzer.
# Warnings are errors, including the feature-gated node code and the fuzz crate
clippy:
    cargo clippy --workspace --all-targets -- -D warnings
    cargo clippy -p edet-node --features malachite --all-targets -- -D warnings
    cargo clippy -p edet-node --features malachite,fuzzing --all-targets -- -D warnings
    CARGO_TARGET_DIR="{{justfile_directory()}}/target" cargo clippy --manifest-path fuzz/Cargo.toml --all-targets -- -D warnings

# Format the three trees
fmt:
    cargo fmt --all
    cargo fmt --manifest-path src-tauri/Cargo.toml --all
    cargo fmt --manifest-path fuzz/Cargo.toml --all

# Check formatting of the three trees (`src-tauri` and `fuzz` are outside the workspace)
fmt-check:
    cargo fmt --all --check
    cargo fmt --manifest-path src-tauri/Cargo.toml --all --check
    cargo fmt --manifest-path fuzz/Cargo.toml --all --check

# The independent max-flow oracle's security probes and the kernel cross-pin
sim:
    python3 sim/run.py --fixtures

# --- a second architecture ------------------------------------------------

# The kernel suite and the swarm corpus built for aarch64 and run under qemu user
# emulation, held to the pins the x86_64 run holds: every capacity bit-identical
# with the independent oracle's, every scene's summary and state root the pinned one.
# An emulator's float is IEEE, so this measures the compiled code (no contraction
# into a fused multiply-add, the libm path) and not a CPU's FPU. `quick` (in `ci`)
# leaves out the corpus's seven longest scenes, 11 to 403 s each natively and about
# nine times that emulated; `all` runs them too. The target is `rust-toolchain.toml`'s
# and links with the toolchain's own `rust-lld` (static musl, no cross C toolchain).
# The kernel suite and the swarm corpus on aarch64 under qemu, against the same pins
arm-pins SCOPE='quick':
    #!/usr/bin/env bash
    set -euo pipefail
    runner=$(command -v qemu-aarch64-static || command -v qemu-aarch64 || true)
    [ -n "$runner" ] || { echo "arm-pins: no qemu-aarch64 (qemu-user, on apt and in nix develop): the gate cannot run" >&2; exit 2; }
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUNNER="$runner"
    target=aarch64-unknown-linux-musl
    cargo nextest run --locked --target "$target" -p edet-kernel
    case "{{SCOPE}}" in
      quick) filter='not (test(=honest_full) | test(=everything) | test(=sybil_farm_x10) | test(=sybil_farm_long) | test(=purchases) | test(=sleeper_seed_member_365) | test(=sleeper_debtor_365))' ;;
      all) filter='all()' ;;
      *) echo "arm-pins: SCOPE is quick or all, not {{SCOPE}}" >&2; exit 2 ;;
    esac
    cargo nextest run --locked --target "$target" -p edet-swarm --test corpus -E "$filter"

# --- the strategy swarm ---------------------------------------------------

# A moved pin is read before re-pinning: a `refused` count at zero is a rule that stopped firing.
# The pinned corpus: behaving agents over the real transition function, all audited
swarm:
    cargo nextest run -p edet-swarm --test corpus --no-capture

# Re-pin the corpus from the tree, then read the diff
swarm-pin:
    EDET_SWARM_PIN=1 cargo nextest run -p edet-swarm --test corpus --no-capture

# Re-pin the state's shape descriptor from the tree, once its converter is written, then read the diff
shape-pin:
    EDET_SHAPE_PIN=1 cargo nextest run -p edet-state --test shape -E 'test(=the_state_has_the_shape_its_stamp_names)'

# Fresh seeds, out of band; stops at the first violated invariant with its replay
swarm-search N='256' FROM='1' POP='everything' TICKS='365':
    cargo run --release -p edet-swarm -- search --from {{FROM}} --count {{N}} --population {{POP}} --ticks {{TICKS}}

# Measure directed proceeds through a bad season (quoted in the paper)
swarm-support N='20' FROM='1' SHARE='0.3' TERMS='30:100' UNLISTED='0':
    cargo run --release -p edet-swarm -- support --seeds {{N}} --from {{FROM}} --share {{SHARE}} --terms {{TERMS}} --unlisted {{UNLISTED}}

# Measure members who never spend, with the rule on and off
swarm-lapse N='8' FROM='1' HOARDERS='0.2' TICKS='365' FADE='2':
    cargo run --release -p edet-swarm -- lapse --seeds {{N}} --from {{FROM}} --hoarders {{HOARDERS}} --ticks {{TICKS}} --fade {{FADE}}

# Measure net producers listing members in need
swarm-producer N='20' FROM='1' SHARE='0.3' SELLS='0.95':
    cargo run --release -p edet-swarm -- producer --seeds {{N}} --from {{FROM}} --share {{SHARE}} --sells {{SELLS}}

# Measure a town hall drained by nobody, a share, or a bill
swarm-municipality N='20' FROM='1' SHARE='0.1' RATE='0.5' AMOUNT='20000' BILL='30:10000':
    cargo run --release -p edet-swarm -- municipality --seeds {{N}} --from {{FROM}} --share {{SHARE}} --rate {{RATE}} --amount {{AMOUNT}} --bill {{BILL}}

# Measure what the carry leaves the honest members, netting in kind or selling only
swarm-carry N='9' FROM='12' TICKS='365':
    cargo run --release -p edet-swarm -- carry --seeds {{N}} --from {{FROM}} --ticks {{TICKS}}

# Measure what the stake fraction bounds and costs, at each value named
swarm-fraction N='16' FROM='1' PHI='1,0.5,0.25' TICKS='365':
    cargo run --release -p edet-swarm -- fraction --seeds {{N}} --from {{FROM}} --phi {{PHI}} --ticks {{TICKS}}

# --- fuzzing and properties ----------------------------------------------

# A fuzz target's working corpus is `fuzz/corpus/<target>` (new inputs go there) and
# the committed seeds are read beside it.
# **The compiler is the pinned stable one, with `-s none`**: no sanitizer, so no `-Z`
# flag and no nightly toolchain (`toolchain-check`); the coverage instrumentation is
# stable `-C` flags. The build keeps overflow checks and debug assertions on, as the
# validator keeps overflow checks. A crash is saved under `fuzz/artifacts/<target>/`:
# `just fuzz-replay` reads it, `cargo fuzz tmin --fuzz-dir fuzz -s none --features
# libfuzzer <target> <file>` minimizes it, and a minimized input of a crash that is
# fixed goes to `fuzz/regressions/<target>/`, where `fuzz-corpus` keeps it fixed.
# The two targets whose inputs are streams of choices (`apply_sequence`, `apply_structured`)
# are allowed to run longer, and the corpus each holds is replayed before SECS counts.
# One fuzz target under cargo-fuzz for SECS seconds (the stable compiler, no sanitizer)
fuzz TARGET SECS='600':
    #!/usr/bin/env bash
    set -euo pipefail
    command -v cargo-fuzz >/dev/null || { echo "cargo-fuzz is not installed: cargo install cargo-fuzz --locked --version '=0.13.2'" >&2; exit 2; }
    mkdir -p "fuzz/corpus/{{TARGET}}" "fuzz/artifacts/{{TARGET}}"
    len=()
    case "{{TARGET}}" in apply_sequence|apply_structured) len=(-max_len=8192) ;; esac
    cargo fuzz run -s none --features libfuzzer "{{TARGET}}" "fuzz/corpus/{{TARGET}}" "fuzz/seeds/{{TARGET}}" \
      -- -max_total_time={{SECS}} -timeout=60 "${len[@]}"

# One build first, so the four do not each wait on the others' compile.
# Every fuzz target for SECS seconds each, four at a time
fuzz-all SECS='600':
    #!/usr/bin/env bash
    set -euo pipefail
    command -v cargo-fuzz >/dev/null || { echo "cargo-fuzz is not installed: cargo install cargo-fuzz --locked --version '=0.13.2'" >&2; exit 2; }
    cargo fuzz build -s none --features libfuzzer
    cargo fuzz list | xargs -P 4 -I{} just fuzz {} {{SECS}}

# Write the seed inputs under `fuzz/seeds/`: real encodings, from the codecs' own writers
fuzz-seeds:
    cargo run --manifest-path fuzz/Cargo.toml --example seeds

# `EDET_FUZZ_TRACE=1` prints each step of `apply_sequence` and `apply_structured`.
# Run one fuzz target over files, on a stable compiler: how a saved crash is read
fuzz-replay TARGET +FILES:
    cargo run --manifest-path fuzz/Cargo.toml --example replay -- {{TARGET}} {{FILES}}

# The target directory is the tree's, so what the other gates built is shared.
# Every fuzz target over its seeds, its minimized crashes and fixed mutations of them (no fuzzer)
fuzz-corpus:
    CARGO_TARGET_DIR="{{justfile_directory()}}/target" cargo nextest run --manifest-path fuzz/Cargo.toml

# The kernel's properties at CASES draws each (`ci` runs the default)
props CASES='4096':
    PROPTEST_CASES={{CASES}} cargo nextest run -p edet-kernel --test properties

# --- civitas: a community of model-driven members --------------------------

# Never in `ci`: a gate that calls a model is a sample. CONFIG from
# `cargo run -p edet-civitas -- config`; needs `model.model` and ANTHROPIC_API_KEY.
# Its `model.price` is read off the provider's page for the model and tier the
# run calls, and names both (a run under another is refused); every dollar
# figure says its rates, and a first smoke's is compared with the provider's bill.
# No recipe loads `.env` for you: the two that call a model source it themselves
# (the repository's `.env`, if there is one, else the shell's own environment),
# so `ci` and every other recipe run without a model key in their environment.
# Live a town of model-driven people over the real ledger (by hand, costs money)
civitas-run CONFIG DIR:
    set -a; [ ! -f .env ] || . ./.env; set +a; cargo run --release -p edet-civitas -- run --config {{CONFIG}} --dir {{DIR}}

# Continue a civitas run from its tape; DAYS bounds this sitting
civitas-resume DIR DAYS='100':
    set -a; [ ! -f .env ] || . ./.env; set +a; cargo run --release -p edet-civitas -- resume {{DIR}} --days {{DAYS}}

# The civitas apparatus with the scripted backend: no model call, no cost
civitas-scripted CONFIG DIR:
    cargo run -p edet-civitas -- run --config {{CONFIG}} --dir {{DIR}} --scripted

# Replay a civitas tape, index it, write violations.md and queue.md
civitas-read DIR:
    cargo run --release -p edet-civitas -- replay {{DIR}}
    cargo run --release -p edet-civitas -- index {{DIR}}
    cargo run --release -p edet-civitas -- report {{DIR}} > {{DIR}}/violations.md
    cargo run --release -p edet-civitas -- queue {{DIR}} > {{DIR}}/queue.md

# Open an indexed civitas run in the player
civitas-player:
    cd ui/player && npm install && npm run dev

# Check the player reads what `civitas index` writes
civitas-shape-check:
    python3 scripts/civitas-shape.py --check

# The pilot tapes' persona figures with their definitions, read off one kept tape (no longer in the paper; not in `ci`: the tapes are not in the repository)
persona-figures DIR:
    python3 -I scripts/persona-figures.py {{DIR}}

# The paper's quadrant bars with their definitions, read off the four towns' indexes (not in `ci`: the tapes are not in the repository)
quadrant-figures USED USED_THINLY TRIED_THEN_LEFT NOT_USED:
    python3 -I scripts/civitas-quadrants.py used={{USED}} used-thinly={{USED_THINLY}} tried-then-left={{TRIED_THEN_LEFT}} not-used={{NOT_USED}}

# What a civitas person carries per call, by block and tier
civitas-prompt CONFIG='' DIR='':
    cargo run --release -p edet-civitas -- prompt {{ if CONFIG != '' { '--config ' + CONFIG } else { '' } }} {{ if DIR != '' { '--dir ' + DIR } else { '' } }}

# The paper's cost tables (not in `ci`: quote a figure with its machine)
cost:
    cargo nextest run --release -p edet-kernel --test cost --run-ignored=only --no-capture --test-threads=1
    cargo nextest run --release -p edet-state --test cost --run-ignored=only --no-capture --test-threads=1

# Rehearse a founding seed against a synthetic year (EDET_SIZE_* variables)
size-seed:
    cargo nextest run --release -p edet-state --test sizing --run-ignored=only --no-capture --test-threads=1

# The first-contact journey and a purchase signed with no node in reach, against a real node, as an ordinary member
e2e: ui-install
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build -p edet-node --features malachite
    HOME_DIR=$(mktemp -d)
    trap 'kill $NODE 2>/dev/null || true; rm -rf "$HOME_DIR"' EXIT INT TERM
    # One validator, power 1, so it reaches quorum alone — this gate is about
    # the app-level journey over a real engine, not about BFT agreement, which
    # `engine-test`'s multi-node cluster covers.
    ./target/debug/edet-node malachite testnet --home "$HOME_DIR" --nodes 1 >/dev/null
    ./target/debug/edet-node malachite --home "$HOME_DIR" --index 0 \
      --client-port 7598 --client-peers "http://127.0.0.1:7598" \
      > "$HOME_DIR/node.log" 2>&1 &
    NODE=$!
    # Wait for the chain's EPOCH to stop moving — not for `/health`, and not
    # merely for height > 0.
    #
    # A fresh genesis starts at epoch 0 while the wall clock is ~20,000 epochs
    # ahead, and `MAX_EPOCH_ADVANCE_PER_BLOCK` caps catch-up at 10,000 per
    # block. The first few blocks therefore race the epoch forward in huge
    # jumps, and a transaction minted during that race — with a validity window
    # a few epochs wide — is already expired (`ET-TX-002`) by the time a
    # proposer includes it. The submit succeeds, the commit never arrives, and
    # it reads as a consensus fault when it is really a clock catching up.
    # Measured here: epoch 10,000 at the first block, 20,663 a moment later.
    #
    # This is invisible to any harness that drives its own clock from block
    # height: it is a property of the code we deploy, and only a real engine
    # node shows it.
    #
    # The condition is exact rather than heuristic: wait until the chain's
    # epoch has REACHED the one wall-clock implies. "Looks stable for a moment"
    # is not good enough — catch-up proceeds in one clamped jump per wall-clock
    # SECOND (`begin_block` is idempotent within a second), so
    # the epoch sits still for ~1s at a time while still climbing. Measured:
    # a poll pair 250 ms apart both read 20,000 and declared it settled, while
    # the true target was 20,663 three seconds later.
    #
    # `|| e=""` matters: with `pipefail`, a curl that cannot connect yet fails
    # the pipeline, and `set -e` would abort during the very startup window
    # this loop is here to wait out.
    want=$(( ($(date +%s) - 600) / 86400 ))
    for i in $(seq 1 240); do
      e=$(curl -sf http://127.0.0.1:7598/network 2>/dev/null \
          | sed -n 's/.*"epoch":\([0-9]*\).*/\1/p') || e=""
      if [ -n "$e" ] && [ "$e" -ge "$want" ]; then break; fi
      sleep 0.25
    done
    node ui/wallet/scripts/e2e-first-contact.mjs http://127.0.0.1:7598
    node ui/wallet/scripts/e2e-offline.mjs http://127.0.0.1:7598

# The client's dependency graph still resolves
tauri-deps:
    cargo metadata --manifest-path src-tauri/Cargo.toml --format-version 1 > /dev/null

# npm: HIGH/CRITICAL in a runtime dependency fail; MODERATE and dev tooling are reported.
# cargo: every known vulnerability fails, in each of the three dependency trees,
# and no advisory is ignored. `unmaintained`/`unsound` kinds are printed, not
# denied (decided).
# Known vulnerabilities in every dependency tree, every tree read each run: the
# exit is the worst of them (2 when a checker did not run)
audit:
    #!/usr/bin/env bash
    set -uo pipefail
    status=0
    worst() { if [ "$1" -gt "$status" ]; then status=$1; fi; }
    python3 scripts/npm-audit.py --prefix ui/wallet --fail-at high || worst $?
    echo "--- cargo ---"
    if ! command -v cargo-audit >/dev/null 2>&1; then
        echo "cargo-audit is not installed, so the Rust advisory floor was NOT checked." >&2
        echo "  install: cargo install cargo-audit --locked   (or: nix develop)" >&2
        exit 2
    fi
    cargo audit || worst 1
    # The client is outside the workspace, so the line above never reads its
    # lockfile: `src-tauri/Cargo.lock` is a second dependency tree, and a green
    # here would otherwise be a claim about the node while the wallet carried
    # whatever it carried.
    echo "--- cargo (client, src-tauri/Cargo.lock) ---"
    cargo audit --file src-tauri/Cargo.lock || worst 1
    # The fuzz crate is a third lockfile, a copy of the root's and what the
    # fuzzer links beside it.
    echo "--- cargo (fuzz, fuzz/Cargo.lock) ---"
    cargo audit --file fuzz/Cargo.lock || worst 1
    exit "$status"

# Everything CI runs; read its exit code (`just ci | tail` reports tail's)
ci: ci-checks ci-engine-1 ci-engine-2 ci-rest

# The four parts of `ci`. GitHub Actions runs each in a job of its own, side by side
# (`.github/workflows/ci.yaml`; `toolchain-check` holds its list to the line above), so a part
# relies on nothing another part built. A new gate goes in one of these lines.
# CI's part one: the static checks, the lints and the workspace's tests
ci-checks: fmt-check paper-constants-check paper-figures-check seed-table-check proof-fixture-check tx-digest-check attest-fixture-check view-shape-check rulebook-check vocabulary-check toolchain-check clippy test fuzz-corpus

# CI's part two: the engine builds, and the first half of its integration tests
ci-engine-1: engine-check engine-test-1

# CI's part three: the second half of the engine's integration tests
ci-engine-2: engine-test-2

# CI's part four: the simulations, the second architecture, the wallet, the client and the audit
ci-rest: sim swarm arm-pins ui-check ui-test e2e tauri-deps tauri-check audit

# --- paper -----------------------------------------------------------------

# Build the paper
paper:
    cd paper && pdflatex -interaction=nonstopmode edet.tex && pdflatex -interaction=nonstopmode edet.tex

# Regenerate the paper's constants from the kernel
paper-constants:
    python3 scripts/paper-constants.py

# Gate: the paper's constants match the kernel's
paper-constants-check:
    python3 scripts/paper-constants.py --check

# Regenerate the paper's swarm figures by running the swarm commands
paper-figures:
    python3 scripts/paper-figures.py

# Gate: the paper's swarm figures match what the commands print now
paper-figures-check:
    python3 scripts/paper-figures.py --check

# Regenerate the paper's seed-turnover table by measuring it
seed-table:
    python3 scripts/seed-table.py

# Gate: the seed table matches what the probe measures
seed-table-check:
    python3 scripts/seed-table.py --check

# --- client cross-pin ------------------------------------------------------

# Regenerate the wallet's inclusion-proof fixtures
proof-fixture:
    python3 scripts/proof-fixture.py

# Gate: the wallet's proof folding matches the node's state root
proof-fixture-check:
    python3 scripts/proof-fixture.py --check

# --- client signing digest -------------------------------------------------

# Regenerate the wallet's signing-digest vectors
tx-digest-fixture:
    python3 scripts/tx-digest-fixture.py

# Gate: the wallet computes the digest it signs as the node does
tx-digest-check:
    python3 scripts/tx-digest-fixture.py --check

# Regenerate the wallet's attestation, envelope, viewer-credential and pass vectors
attest-fixture:
    python3 scripts/attest-fixture.py

# Gate: the wallet recomputes what validators sign, what is sealed, what a credential signs and the pass it shows a seller
attest-fixture-check:
    python3 scripts/attest-fixture.py --check

# --- client view shapes ----------------------------------------------------

# Report view fields the wallet declares that no node serves
view-shape:
    python3 scripts/view-shape.py

# Gate: every view field the wallet declares, a node serves
view-shape-check:
    python3 scripts/view-shape.py --check

# --- toolchain -------------------------------------------------------------

# Gate: one compiler -- rust-toolchain.toml, flake.nix, the workflows and the rustc that runs agree
toolchain-check:
    python3 scripts/toolchain-check.py --check

# --- rulebook --------------------------------------------------------------

# Gate: the rulebook's codes, cards and version are the ledger's
rulebook-check:
    python3 scripts/rulebook-check.py --check

# --- vocabulary ------------------------------------------------------------

# Gate: the prose says covered/uncovered (paper, README, CLAUDE.md, rulebook, en.json, the civitas brief, the player's README), and the six locale files only the wallet's words
vocabulary-check:
    python3 scripts/vocabulary-check.py --check

# --- ui --------------------------------------------------------------------

# Install the wallet's dependencies
ui-install:
    cd ui/wallet && npm install

# Type-check the wallet
ui-check: ui-install
    cd ui/wallet && npm run check

# The wallet's tests
ui-test: ui-install
    cd ui/wallet && npm test

# --- tauri desktop/mobile client -------------------------------------------
# Run the desktop client against a node started beside it
tauri:
    #!/usr/bin/env bash
    set -euo pipefail
    HOME_DIR=$(mktemp -d /tmp/edet-tauri-node.XXXXXX)
    cargo build -q -p edet-node --features malachite
    trap 'kill $NODE 2>/dev/null || true; rm -rf "$HOME_DIR"' EXIT INT TERM
    ./target/debug/edet-node malachite testnet --home "$HOME_DIR" --nodes 1 >/dev/null
    ./target/debug/edet-node malachite --home "$HOME_DIR" --index 0 --client-port 7001 &
    NODE=$!
    echo "node on http://127.0.0.1:7001 — pick \"a node you run yourself\" in the wizard"
    echo "founder recovery phrases:"
    cargo run -q -p edet-node -- dev-phrases --members 5 | sed 's/^/  /'
    nix develop .#tauri --command bash -c "cd src-tauri && cargo tauri dev"

# Build the desktop bundle
tauri-build:
    nix develop .#tauri --command bash -c "cd src-tauri && cargo tauri build"

# Compile the client backend (nix's webkit/gtk or the system's; never a skip)
tauri-check:
    #!/usr/bin/env bash
    set -euo pipefail
    if command -v nix >/dev/null 2>&1; then
        nix develop .#tauri --command bash -c "cd src-tauri && cargo build --locked"
    else
        echo "no nix — building against the system webkit/gtk"
        cd src-tauri && cargo build --locked
    fi

# --- android ---------------------------------------------------------------
# Build the debug APK for one ABI
android-apk ABI='aarch64':
    nix develop .#android --command bash -c "cd src-tauri && cargo tauri android build --debug --apk --target {{ABI}}"

# Install the APK; refuses one older than the sources
android-install:
    #!/usr/bin/env bash
    set -euo pipefail
    APK=src-tauri/gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk
    if [ ! -f "$APK" ]; then
        echo "no APK at $APK — run \`just android-apk\` first" >&2
        exit 1
    fi
    STALE=$(find crates ui/wallet/src ui/wallet/package.json src-tauri/src src-tauri/Cargo.toml Cargo.lock \
        src-tauri/capabilities \
        src-tauri/gen/android/edet-keystore/src src-tauri/gen/android/edet-keystore/build.gradle.kts \
        src-tauri/gen/android/edet-background/src src-tauri/gen/android/edet-background/build.gradle.kts \
        src-tauri/gen/android/app/src/main/java src-tauri/gen/android/app/build.gradle.kts \
        src-tauri/gen/android/settings.gradle \
        -newer "$APK" -print -quit 2>/dev/null || true)
    # Every tracked source the APK is built from: `edet-keystore/src` covers
    # both `main` and `androidTest`, `edet-background/src` the service and its
    # merged manifest, and `app/src/main/java` the one file of the app module
    # that is ours — `MainActivity.kt`, which is what re-resumes the WebView.
    if [ -n "$STALE" ]; then
        echo "the APK is older than the tree — $STALE has changed since it was built" >&2
        echo "  it was built $(date -r "$APK" '+%Y-%m-%d %H:%M')" >&2
        echo "  run \`just android-apk\` before installing, or this tests the code you had then" >&2
        exit 1
    fi
    adb install -r "$APK"

# `adb reverse tcp:7001` makes the handset's `localhost:7001` (the `local`
# network) land on the node started here; it is re-made every run, since it
# does not survive an unplug. The log filter keeps `RustStdoutStderr` (panics)
# and `Tauri/Console` (the WebView's console, where the UI's warnings go).
#
# The walk: 1. choose a network, create the keys, seal the vault; 2. kill the
# app and reopen: the keys come back without the phrase; 3. sign and watch it
# commit; 4. back up and restore (or move to a second handset): the app shows
# the recovery-phrase copy, never a broken store or a fresh key over the dead
# blob; 5. restore from the phrase, sign and commit again.
#
# The secure window: a screenshot of the pay QR is taken; one of the phrase
# being created or typed, or of the open "Backup file" fold, is refused (and
# a screen recording shows black there); the recents list shows no thumbnail
# of any screen, on an API 33 handset and on an older one (where only the
# flag `onPause` raises stands behind it); back from recents to the QR, a
# screenshot is taken again.
#
# Background mode (SURVIVAL, not latency): background the app, screen off,
# leave it N minutes, THEN open a purchase (`../edet-lan/tools/newcomer-sim.mjs`),
# armed and unarmed in one sitting. `adb shell dumpsys activity services
# org.edet.client` shows `isForeground=true types=0x40000000` (specialUse).
# Doze: `dumpsys deviceidle force-idle` / `unforce`. Battery: `dumpsys
# batterystats --reset`, an hour, then `batterystats org.edet.client`. With a
# passphrase set, `am kill org.edet.client` must leave "Unlock to keep
# deciding" and nothing signed. First check the chain CAN measure it: a
# counterparty at the cold-start ceiling is held, so raise `accept` for the
# probe, and a buyer without write headroom gets `ET-BND-001`.
# Build, install, start a node, reverse :7001 onto the phone, follow the log
android-run ABI='aarch64': (android-apk ABI) android-install
    #!/usr/bin/env bash
    set -euo pipefail
    HOME_DIR=$(mktemp -d /tmp/edet-android-node.XXXXXX)
    cargo build -q -p edet-node --features malachite
    trap 'kill $NODE 2>/dev/null || true; adb reverse --remove tcp:7001 2>/dev/null || true; rm -rf "$HOME_DIR"' EXIT INT TERM
    ./target/debug/edet-node malachite testnet --home "$HOME_DIR" --nodes 1 >/dev/null
    ./target/debug/edet-node malachite --home "$HOME_DIR" --index 0 --client-port 7001 \
      > "$HOME_DIR/node.log" 2>&1 &
    NODE=$!
    until curl -sf --max-time 1 http://127.0.0.1:7001/health >/dev/null 2>&1; do sleep 0.2; done
    adb reverse tcp:7001 tcp:7001
    echo "node on :7001, reachable from the phone as http://localhost:7001"
    echo "founder recovery phrases (restore one to act as a member):"
    cargo run -q -p edet-node -- dev-phrases --members 5 | sed 's/^/  /'
    adb logcat -c
    adb shell monkey -p org.edet.client -c android.intent.category.LAUNCHER 1 >/dev/null
    echo "following logcat — Ctrl-C to stop (that also stops the node)"
    adb logcat -s RustStdoutStderr:V AndroidRuntime:E Tauri/Console:V

# --- android custody -------------------------------------------------------

# The instrumented custody test on exactly one attached handset
android-custody-device:
    #!/usr/bin/env bash
    set -euo pipefail
    DEVICES=$(adb devices | awk 'NR>1 && $2=="device" {print $1}')
    COUNT=$(printf '%s\n' "$DEVICES" | grep -c . || true)
    if [ "$COUNT" -ne 1 ]; then
        echo "android-custody-device: exactly one attached device is required, found $COUNT" >&2
        exit 2
    fi
    echo "running the instrumented custody test on $DEVICES"
    nix develop .#android --command bash -c '
        set -euo pipefail
        cd src-tauri/android-custody
        ../gen/android/gradlew --no-daemon :edet-keystore:connectedDebugAndroidTest
    '
    echo "custody round trip passed on $DEVICES; the report is under src-tauri/gen/android/edet-keystore/build/reports/androidTests/connected/"

# The background module (`AcceptanceService`, `BackgroundPlugin`) compiled from
# the custody root, as the `background` job of `android-custody.yaml` does: the
# app project cannot be configured on a checkout that has not cross-built the
# app, so short of `android-apk` nothing else compiles it. No device, no NDK,
# no `tauri android init`; the Gradle is the android shell's own.
# Compile edet-background without the app (custody root, no device)
android-background-check:
    nix develop .#android --command bash -c "cd src-tauri/android-custody && gradle --no-daemon :edet-background:assembleDebug"

# --- clusters --------------------------------------------------------------

# N loopback validators as separate processes, heights printed
malachite-cluster N='4':
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build -p edet-node --features malachite
    BIN=target/debug/edet-node
    HOME_DIR=$(mktemp -d /tmp/edet-malachite-cluster.XXXXXX)
    "$BIN" malachite testnet --home "$HOME_DIR" --nodes {{N}}
    "$BIN" malachite seed-tx --home "$HOME_DIR" --nodes {{N}} --debtor 0 --creditor 1 --amount 10
    pids=()
    cleanup() { kill "${pids[@]}" 2>/dev/null || true; }
    trap cleanup EXIT INT TERM
    for i in $(seq 0 $(({{N}}-1))); do
      "$BIN" malachite --home "$HOME_DIR" --index "$i" > "$HOME_DIR/$i.log" 2>&1 &
      pids+=($!)
    done
    echo "{{N}} Malachite validators on loopback, home $HOME_DIR. Ctrl-C to stop."
    echo "logs: $HOME_DIR/<i>.log"
    while true; do
      sleep 2
      line=""
      for i in $(seq 0 $(({{N}}-1))); do
        f="$HOME_DIR/$i/status.json"
        if [ -f "$f" ]; then
          h=$(python3 -c "import json;d=json.load(open('$f'));print(d['height'])" 2>/dev/null || echo '?')
          s=$(python3 -c "import json;d=json.load(open('$f'));print(d['state_hash'][:12])" 2>/dev/null || echo '?')
          line="$line  node$i height=$h hash=$s"
        else
          line="$line  node$i (no commit yet)"
        fi
      done
      echo "$line"
    done

# Quorum is ceil(2N/3); restore a printed founder phrase in each window.
# N validators serving the client API, plus one wallet dev server each
dev N='2':
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build -p edet-node --features malachite
    ( cd ui/wallet && npm install --silent )
    BIN=target/debug/edet-node
    HOME_DIR=$(mktemp -d /tmp/edet-malachite-dev.XXXXXX)
    # The set each wallet is declared beside the chain id, as a real chain's
    # publisher declares it: printed by the step that wrote the genesis, never
    # read off a node.
    VALSET=$("$BIN" malachite testnet --home "$HOME_DIR" --nodes {{N}} | tee /dev/stderr | awk '/^validator set fingerprint /{print $4}')
    [ -n "$VALSET" ] || { echo "malachite testnet printed no validator set fingerprint" >&2; exit 1; }
    PEERS=$(seq 0 $(({{N}}-1)) | awk '{printf "%shttp://127.0.0.1:%d", (NR>1?",":""), 7301+$1}')
    CORS=$(seq 0 $(({{N}}-1)) | awk '{printf "%s%d", (NR>1?",":""), 5173+$1}')
    pids=()
    cleanup() { kill "${pids[@]}" 2>/dev/null || true; }
    trap cleanup EXIT INT TERM
    for i in $(seq 0 $(({{N}}-1))); do
      "$BIN" malachite --home "$HOME_DIR" --index "$i" \
        --client-port $((7301+i)) --client-peers "$PEERS" --cors-port "$CORS" \
        > "$HOME_DIR/$i.log" 2>&1 &
      pids+=($!)
    done
    for i in $(seq 0 $(({{N}}-1))); do
      ( cd ui/wallet && EDET_NODE="http://127.0.0.1:$((7301+i))" EDET_CHAIN="edet-dev" EDET_VALSET="$VALSET" \
        npx vite --port $((5173+i)) --strictPort > "/tmp/edet-malachite-ui-$i.log" 2>&1 ) &
      pids+=($!)
    done
    echo "{{N}} devices on the Malachite engine:"
    for i in $(seq 0 $(({{N}}-1))); do
      echo "  device $i  →  http://localhost:$((5173+i))   (node :$((7301+i)))"
    done
    echo "founder recovery phrases (restore one per window):"
    "$BIN" dev-phrases --members {{N}} | sed 's/^/  /'
    echo "node logs $HOME_DIR/<i>.log · ui logs /tmp/edet-malachite-ui-*.log"
    wait

