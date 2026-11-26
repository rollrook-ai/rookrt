# rookrt

The RookLang runtime (the Rust crates under `crates/`) and rook's host side (`host/`: the `rookrt` command, rook-client, rook-link, rook-hooks, rook-playbook, rook-session, rook-agent and `host/setup.sh`, which installs them all). roost, the server rook talks to, lives in rollrook-ai/rollrook; its `server/API.md` is the contract.

## Everyday commands

    cargo test && cargo clippy --all-targets -- -D warnings && cargo fmt --check
    python3 -m unittest discover -s host/tests -t .                      # without roost: those tests skip
    ROOST_DIR=~/src/rollrook/server python3 -m unittest discover -s host/tests -t .
    /usr/bin/python3 -m unittest discover -s host/tests -t .            # macOS's stock 3.9, the oldest the host scripts support (roost needs 3.10, so its tests skip)

## Rules learned the hard way

- **Never touch the user's live tmux server, `~/.tmux.conf`, `~/.claude/settings.json` or `$CODEX_HOME` while testing.** Run `host/setup.sh` and the hooks against a fake `HOME`, `CLAUDE_CONFIG_DIR`, `CODEX_HOME` and `XDG_CONFIG_HOME`, with `TMUX` and `TMUX_PANE` unset and `TMUX_TMPDIR` in the fake tree, so it finds no server to reload.
- **Run `host/setup.sh --no-service` when testing.** A fake `HOME` does not isolate launchd or systemd: without the flag, setup registers rook-link with the user's real service manager.
- **Never run `rook-agent` outside tmux.** Its bare `tmux` calls land on the default socket and write agent state onto live sessions.
- **A test tmux server needs a short socket path.** `cd` into a short test directory and use `tmux -S ./t.sock`.
- **The status bar renders in tmux's own format language.** A `#()` in it breaks the one-second redraw; keep rendering free of subprocesses.
- **`host/setup.sh` installs from `main` on GitHub** when run through `curl | bash`, so a change reaches users only once it is pushed.
- **Every commit builds and passes tests on its own; commit messages are one-line Conventional Commits with no code agent attribution.**
