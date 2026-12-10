# Replay client

`ade-replay` is the Claude Code stand-in for development and sandbox projects.
Build it with `cargo build --locked -p ade-core --bin ade-replay`. Point the
Claude launch account's program at the built binary. Run it in a disposable Git
checkout with an initial commit and a separate Claude home for replay sessions.

Set `ADE_REPLAY_SCENARIO` to the absolute path of a scenario JSON file and set the
launch account's home so ADE passes `CLAUDE_CONFIG_DIR`. The client reads the
planner's `--settings` file and accepts its new-session and resume flags, title,
model, effort, and optional first prompt. It reads ADE's terminal and generation
identifiers from the launch environment. It uses only the ADE hook and status
line commands in the settings, with the native local forwarder, and disables
status line chaining.

The four files under [scenarios](scenarios/) cover an ordinary task with tool
approval, two rounds of review, a simulated red and green CI run, and a
simulated usage limit. Each scenario has a name, a delay between steps in
milliseconds, and a list of steps. A launch prompt replaces the first scripted
prompt that runs. The steps print terminal output and send Claude-shaped hook
reports. Reply steps add synthetic assistant usage to the session JSONL. Limit
steps report a stopped turn and a future reset time. Git steps edit and commit
only the named root-level file. The CI result messages are scripted.

The transcript also holds the scenario fingerprint and progress needed by
`--resume`. Resume takes the same scenario file contents and continues after
the last completed step. It leaves a finished scenario's files and usage
alone. Run the scenario with a new session ID to start again.
