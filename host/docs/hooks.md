# Code-agent hooks

rook learns what its agents do through their hooks: each turn's state for the status bar (`rook-agent`), the transcript upload (`rook-session upload`), the cookbook offered and carried over (`rook-cookbook`), and the events and cookbook runs sent to roost (`rook-client event hook`, which hands a cookbook's program on to `runa-rt hook`). Only the agents rook starts have them. A Claude Code or Codex you start by hand, in a terminal, VS Code or a tmux session of your own, runs none of rook's hooks.

## Where they live

`rook-hooks install`, run by setup and again by `rook login`, `rook connect` and `rook disconnect`, writes them into two files of rook's own, readable by you alone:

| File | Read by | Shape |
|---|---|---|
| `~/.config/rook/claude-settings.json` | Claude Code, as `claude --settings <file>` | a settings file holding only `hooks`, keyed by event as in `settings.json` |
| `~/.config/rook/codex-hooks.json` | rook, which hands each event's hooks to Codex as `codex -c hooks.<Event>=[...]` | Codex's `hooks.json`: `{"hooks": {"<Event>": [{"hooks": [{"type": "command", "command": "..."}]}]}}` |

Both hold the status bar's hooks always, and the upload, cookbook and event hooks once the machine is connected to roost. The commands name rook's tools as `$HOME/.local/bin/rook-<tool>`, expanded by the hook's own shell as it fires. `rook-hooks remove` deletes both files.

## How an agent gets them

Every place rook starts an agent passes them on the command line, before the harness's own options:

- a `spawn` from roost (RollRook, Raven, `runa-gdb start`, a team launch), for every account: `CLAUDE_CONFIG_DIR=~/.claude-work claude --settings ~/.config/rook/claude-settings.json -- <prompt>`
- a `resume`, and the sessions rook-link starts again after the machine restarted: `claude --settings <file> --resume <id>`, `codex -c ... resume <id>`
- `rook claude [args]` and `rook codex [args]`, which start the harness in the current pane as one of rook's agents (`ROOK_SESSION=1`), for an agent you start yourself in a rook tab. A plain `claude` or `codex` there has no hooks, and its tab shows no state.

Codex runs a hook only once it is trusted. A hook given with `-c` is trusted the way Codex's `/hooks` trusts one: its hash, under `hooks.state."/<session-flags>/config.toml:<event>:<group>:<index>"` in the account's `config.toml` (`~/.codex/config.toml`, or the `CODEX_HOME` the agent starts with). rook writes those entries as it starts Codex, so nobody has to run `/hooks`; the hash is Codex's own, sha256 of the hook as Codex reads it (its event, matcher and handler with the timeout filled in) as sorted, compact JSON. The entries trust nothing but the exact commands rook passes on the command line, so an agent you start by hand still runs no hook of rook's.

Raven needs neither file: RollRook starts it with `--setting-sources project` and the runa-rt hooks in its own workspace's `.claude/settings.json`, and Codex with `--ignore-user-config`. The agents Raven asks roost to start come through `spawn` like the others.

## Older installs

Until now rook merged its hooks into `~/.claude/settings.json`, each account folder's `~/.claude-<name>/settings.json`, and Codex's `~/.codex/hooks.json`, so every agent you started anywhere ran them, and a hook naming a tool rook had since renamed (`rook-playbook`) broke every prompt. `rook-hooks install` takes them back out of all of those, and of `$CLAUDE_CONFIG_DIR` and `$CODEX_HOME`'s: every hook whose command runs `~/.local/bin/rook-agent`, `rook-session`, `rook-cookbook`, `rook-playbook`, `rook-client` or `rook-music`, vibebox's `~/.local/bin/vbox-*`, or `rookrt hook` / `runa-rt hook`. Your own hooks, the groups and matchers they sit in, and every other key stay as they were; an event left with no hooks goes, and so does a `hooks` key left empty, and a Codex `hooks.json` left holding nothing. A file it changes is copied first to `<file>.rook-backup-<YYYYmmdd-HHMMSS>` beside it; a file holding nothing of rook's is not touched, so running it again changes nothing.

Agents that were running when setup took the hooks out read their settings again and stop running them: their panes keep the state they last showed, rook-link still sees them end, and once started again by rook (`resume`, or after a restart) they have rook's hooks again.
