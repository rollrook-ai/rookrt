# runa-rt

runa-rt is the Runa runtime: it runs a cookbook's compiled program (runa-bin, from [runa-cc](../runa-cc)) between a code agent's turns, handing the agent one step or question at a time from its Claude Code, Codex or Antigravity hooks, and keeps every run as an append-only event log. From the log any point of a run can be replayed and inspected, forked with another answer, and compared with another run. It is for rook, which calls it from its hooks and installs it as part of `runa-rt`, its command line, and for runa-gdb, which debugs runs through it.

The host side of rook lives here too, in [host/](host/): the `runa-rt` command (tmux sessions, the link to roost, the agents' hooks), which runs cookbooks through this runtime. `curl -fsSL https://rollrook.com/install.sh | bash` installs both, with runa-gdb and runa-cc, signs the machine in to roost with `runa-rt login` ([signing in](host/docs/link.md#signing-in)) and keeps them up to date ([updates](host/docs/link.md#updates)); `bash host/setup.sh` does the same from a checkout. roost, the server it talks to, is in [rollrook-ai/rollrook](https://github.com/rollrook-ai/rollrook), whose [server/API.md](https://github.com/rollrook-ai/rollrook/blob/main/server/API.md) is the contract between them.

runa-rt was called rookrt before.

## Usage

    cargo build --release
    runa-cc build release.runa -o release.runabin
    target/release/runa-rt run start --program release.runabin --session "$SESSION" --project ~/src/app
    echo '{"session_id": "'"$SESSION"'"}' | target/release/runa-rt hook claude Stop
    RUNA_RT_SESSION="$SESSION" target/release/runa-rt answer yes --why "the tests pass"
    target/release/runa-rt status --session "$SESSION"

Runs are kept under `--state-dir`, else `RUNA_RT_STATE_DIR`, else `~/.local/state/runa-rt`. `cargo test` runs the tests, which compile their programs with runa-cc from `../runa-cc`. The host's tests run with `python3 -m unittest discover -s host/tests -t .`; those that need a roost of their own run when `ROOST_DIR` names the `server/` of a rollrook-ai/rollrook checkout, and are skipped otherwise.

See [docs/hooks.md](docs/hooks.md) for what each hook does and how it differs from rook-caw, [docs/event-log.md](docs/event-log.md) and [docs/state.md](docs/state.md) for the formats, [docs/data-flow.md](docs/data-flow.md) for context, fork and diff, and [docs/debugger.md](docs/debugger.md) for the debugger and the debug protocol it serves to [runa-gdb](https://github.com/rollrook-ai/runa-gdb).
