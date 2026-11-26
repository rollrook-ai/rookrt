# rookrt

rookrt is the RookLang runtime: it runs a playbook's compiled program (rookbin, from [rookcc](../rookcc)) between a code agent's turns, handing the agent one step or question at a time from its Claude Code or Codex hooks, and keeps every run as an append-only event log. From the log any point of a run can be replayed and inspected, forked with another answer, and compared with another run. It is for rook, which calls it from its hooks and installs it as part of `rookrt`, its command line, and for rook-gdb, which debugs runs through it.

## Usage

    cargo build --release
    rookcc build release.rook -o release.rookbin
    target/release/rookrt run start --program release.rookbin --session "$SESSION" --project ~/src/app
    echo '{"session_id": "'"$SESSION"'"}' | target/release/rookrt hook claude Stop
    ROOKRT_SESSION="$SESSION" target/release/rookrt answer yes --why "the tests pass"
    target/release/rookrt status --session "$SESSION"

Runs are kept under `--state-dir`, else `ROOKRT_STATE_DIR`, else `~/.local/state/rookrt`. `cargo test` runs the tests, which compile their programs with rookcc from `../rookcc`.

See [docs/hooks.md](docs/hooks.md) for what each hook does and how it differs from rook-caw, [docs/event-log.md](docs/event-log.md) and [docs/state.md](docs/state.md) for the formats, [docs/data-flow.md](docs/data-flow.md) for context, fork and diff, and [docs/debugger.md](docs/debugger.md) for the debugger and the debug protocol it serves to [rook-gdb](https://github.com/rollrook-ai/rook-gdb).

Pushing a tag `vX.Y.Z` builds `rookrt-<target>.tar.gz` for macOS and Linux, arm64 and x86-64, into a GitHub release (`.github/workflows/release.yml`), which rook's setup installs. Since rookcc is private, the workflow reads it with the repository secret `ROOKCC_READ_TOKEN`, a token that can read rollrook-ai/rookcc.
