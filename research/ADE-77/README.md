# ADE desktop and storage measurements

The product under measurement is commit `5d2065b140516f383ed981dcc580d02b9dd73b5b`. The research crate has its own lockfile and workspace. It does not enter the product build.

## Native screen and core I/O

Build the UI, desktop and sandbox core from the repository root. The UI and desktop binaries use the production entry points. The core adds built-in local replay agents for the measurement. The Fedora measurement used Xvfb, WebKitGTK 4.1 development files, a C compiler, Node, Git and strace.

```fish
mkdir -p .tmp
set -lx TMPDIR (mktemp -d "$PWD/.tmp/ade77-build.XXXXXX")
nice -n 19 ionice -c3 timeout 120s bun install --frozen-lockfile
nice -n 19 ionice -c3 timeout 120s bun run build
nice -n 19 ionice -c3 timeout 150s cargo build --locked --release -j 5 -p ade-core -p ade-desktop
nice -n 19 ionice -c3 timeout 150s cargo build --locked --release -j 4 -p ade-core --features sandbox --bin ade-core --bin ade-replay
```

Allow each command to finish before starting the next. A cold build can require a second bounded build using Cargo's existing incremental output. The native script creates a new private home and XDG profile, uses a separate virtual display and prints the scratch directory. Each invocation is independent.

```fish
nice -n 19 ionice -c3 timeout --kill-after=5s 55s bash research/ADE-77/run-native.sh fast
nice -n 19 ionice -c3 timeout --kill-after=5s 55s bash research/ADE-77/run-native.sh slow
nice -n 19 ionice -c3 timeout --kill-after=5s 115s bash research/ADE-77/run-native.sh io
```

`fast` uses the synthetic project and five built-in sandbox roles. `slow` adds a local version probe that sleeps for 150 ms. `io` extends active replay so five running roles span a 30-second quiet window and a 60-second active window. The active window starts the desktop, visits the screens five times and restarts one sandbox role. It traces successful calls to the SQLite database, WAL and SHM only.

Set `fast`, `slow` and `io` below to the scratch directories printed by those three invocations. Use another directory for generated results if retaining the committed evidence.

```fish
node research/ADE-77/collect.mjs ipc "$fast" fast
node research/ADE-77/collect.mjs ipc "$slow" slow
node research/ADE-77/collect.mjs io "$io"
node research/ADE-77/collect.mjs ipc "$io" io
node research/ADE-77/collect.mjs screens research/ADE-77/raw screens-fast.ndjson
node research/ADE-77/collect.mjs screens research/ADE-77/raw screens-slow.ndjson
```

The native probe reports a synthetic DOM-click timestamp, DOM readiness, animation-frame readiness and completed JSON IPC exchanges observed from the click through 180 ms after readiness. This includes some teardown operations for the outgoing tab. Terminal readiness is the xterm surface. Physical input, display scanout and first terminal glyph timing are outside the probe. The core timings are separate request-handler observations. The scratch traces stay local. Committed records carry operation names, states, timings and byte counts.

## Storage benchmark

Use new output directories. The harness seeds all engines identically, warms them and emits one row per operation. Its 200 reads per trial combine point reads and 12-row scans. Its 60 commits combine one- and four-key updates. Trials rotate engine order. Percentiles use the nearest rank. Payloads are generated locally and written or returned in each operation. Reads consume a byte and length of each value, without modeling ADE's JSON decoding.

```fish
set -lx CARGO_TARGET_DIR "$PWD/.tmp/ade77-storage-target"
set -l lab (mktemp -d "$PWD/.tmp/ade77-storage.XXXXXX")
set -lx TMPDIR "$lab"
nice -n 19 ionice -c3 timeout 150s cargo build --locked --release -j 4 --manifest-path research/ADE-77/Cargo.toml
for payload in 768 2304
    nice -n 19 ionice -c3 timeout 60s "$CARGO_TARGET_DIR/release/ade-77-storage-research" "$lab/engines-$payload" "$payload" 200 60 > "$lab/storage-$payload.tsv"
    node research/ADE-77/collect.mjs storage "$lab" "storage-$payload.tsv"
end
```

The separate SQL profile takes only a scratch database copied from a consistent snapshot. Use SQLite to check the scratch copy, and preserve the paired WAL if the source has an incomplete checkpoint. The profile writes query labels, row counts, total scalar bytes and time. It never emits values.

```fish
sqlite3 -readonly "$lab/copy/ade.sqlite3" 'PRAGMA integrity_check; PRAGMA user_version; PRAGMA page_size; PRAGMA page_count;'
nice -n 19 ionice -c3 timeout 30s "$CARGO_TARGET_DIR/release/ade-77-storage-research" --sqlite-copy "$lab/copy/ade.sqlite3" > "$lab/sqlite-copy.tsv"
sqlite3 -readonly -header -tabs "$lab/copy/ade.sqlite3" "SELECT name, sum(pgsize) AS leaf_bytes, sum(ncell) AS leaf_cells, round(1.0 * sum(payload) / nullif(sum(ncell),0),1) AS mean_leaf_payload_bytes FROM dbstat WHERE pagetype='leaf' GROUP BY name ORDER BY name;"
```

The I/O trace reports calls and bytes at the filesystem interface. It does not count SQLite queries satisfied from cache or physical device I/O. The microbenchmark has one connection or writer, warm reads, synthetic payloads and a small working set. The filesystem comparison offers atomic replacement per file and syncs the parent directory, so it has different multi-key recovery semantics.
