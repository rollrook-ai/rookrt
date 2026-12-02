# Code-agent hooks

rook learns what its agents do through their hooks: each turn's state for the status bar (`rook-agent`), the transcript upload (`rook-session upload`), the cookbook offered and carried over (`rook-cookbook`), and the events and cookbook runs sent to roost (`rook-client event hook`, which hands a cookbook's program on to `runa-rt hook`). Only the agents rook starts have them. A Claude Code or Codex you start by hand, in a terminal, VS Code or a tmux session of your own, runs none of rook's hooks. Antigravity (`agy`) takes hooks from no command line, so rook's are a plugin every `agy` runs, and they do nothing in an `agy` rook did not start ([below](#antigravity)).

## Where they live

`rook-hooks install`, run by setup and again by `rook login`, `rook connect` and `rook disconnect`, writes them into two files of rook's own, readable by you alone:

| File | Read by | Shape |
|---|---|---|
| `~/.config/rook/claude-settings.json` | Claude Code, as `claude --settings <file>` | a settings file holding only `hooks`, keyed by event as in `settings.json` |
| `~/.config/rook/codex-hooks.json` | rook, which hands each event's hooks to Codex as `codex -c hooks.<Event>=[...]` | Codex's `hooks.json`: `{"hooks": {"<Event>": [{"hooks": [{"type": "command", "command": "..."}]}]}}` |

Both hold the status bar's hooks always, and the upload, cookbook and event hooks once the machine is connected to roost. The event hooks include `SubagentStart` and `SubagentStop` for both harnesses: a subagent's start and end go to roost as an agent of its own, and its turn end to the cookbook's run, which keeps a subagent running a job going with the job's next step ([runa-rt's hooks](../../docs/hooks.md#jobs-in-subagents)). The commands name rook's tools as `$HOME/.local/bin/rook-<tool>`, expanded by the hook's own shell as it fires. `rook-hooks remove` deletes both files, and rook's Antigravity plugin.

## How an agent gets them

Every place rook starts an agent passes them on the command line, before the harness's own options:

- a `spawn` from roost (RollRook, Raven, `runa-gdb start`, a team launch), for every account: `CLAUDE_CONFIG_DIR=~/.claude-work claude --settings ~/.config/rook/claude-settings.json -- <prompt>`
- a `resume`, and the sessions rook-link starts again after the machine restarted: `claude --settings <file> --resume <id>`, `codex -c ... resume <id>`
- `rook claude [args]` and `rook codex [args]`, which start the harness in the current pane as one of rook's agents (`ROOK_SESSION=1`), for an agent you start yourself in a rook tab. A plain `claude` or `codex` there has no hooks, and its tab shows no state.

Codex runs a hook only once it is trusted. A hook given with `-c` is trusted the way Codex's `/hooks` trusts one: its hash, under `hooks.state."/<session-flags>/config.toml:<event>:<group>:<index>"` in the account's `config.toml` (`~/.codex/config.toml`, or the `CODEX_HOME` the agent starts with). rook writes those entries as it starts Codex, so nobody has to run `/hooks`; the hash is Codex's own, sha256 of the hook as Codex reads it (its event, matcher and handler with the timeout filled in) as sorted, compact JSON. The entries trust nothing but the exact commands rook passes on the command line, so an agent you start by hand still runs no hook of rook's.

## Antigravity

Antigravity CLI reads hooks only from a project's `.agents/hooks.json`, `~/.gemini/config/hooks.json` and the plugins installed in it; a `--settings` of its own does not take them. So `rook-hooks install` writes a plugin named `rook` to `~/.config/rook/agy-plugin/` (`plugin.json` and `hooks.json`, the same hooks as Claude Code's, as Antigravity names its events) and, where `agy` is installed, installs it with `agy plugin install`, which copies it to `~/.gemini/config/plugins/rook`; an `agy` installed after rook gets it from rook-link within a minute, or as the next spawn starts ([link.md](link.md#code-agents-installed-after-rook)). It installs it again only when what it wrote differs from the copy there; a plugin you turned off with `agy plugin disable rook` stays off. `rook-hooks remove` runs `agy plugin uninstall rook`.

| Event | Hooks |
|---|---|
| `SessionStart` | `rook-agent set idle`, `rook-session upload agy`, `rook-cookbook session-start agy`, `rook-client event hook agy` |
| `PreInvocation`, before each model call; the first of a turn (`invocationNum` 0) stands for the prompt | `rook-agent set busy`, `rook-cookbook context agy`, `rook-client event hook agy` |
| `PostToolUse` (`matcher` `*`) | `rook-client event hook agy` |
| `Stop` | `rook-agent set idle`, `rook-session upload agy`, `rook-client event hook agy` |

Every `agy` runs the plugin, wherever it was started, so each command first ends at once, printing nothing, unless the agent was started by rook (`ROOK_SESSION=1`) or runs in a tmux pane, and the tools then do nothing in a pane rook did not open, as for the other harnesses: a plain `agy` in a terminal of your own reports nothing, and one in a rook tab reports like one `runa-rt agy` starts. There is no `PreToolUse` hook, as Antigravity takes an answer with no `decision` as a denial of the tool call, and nothing for an approval or a question the agent waits on, nor for a session's end, which Antigravity has no event for. An Antigravity subagent is a conversation of its own, in the same `agy` and the same pane, and fires these hooks under its own `conversationId`, naming no parent. Its transcript's first step, once written, is the message its parent started it with (`[Message] … sender=<parent> …`, `AgyHook.subagent_parent`): its `Stop` and `PostToolUse` go to the run its parent's session drives (`runa-rt hook agy`, which takes them as the parent's subagent's), and it never starts a run of its own. Its first hooks come before its transcript is written, so no run starts for any Antigravity conversation before the user's first words in it (`lastUserInput`), which a subagent never has. Its other hooks are as a session's: the status bar's state, the transcript upload and the cookbook hooks fire for it too. Whether a session has rook's hooks is whether the plugin is installed and on (`RookHooks.is_agy_plugin_on`: its `hooks.json` under `~/.gemini/config/plugins/rook`, and no `"enabled": false` for it in `~/.gemini/config/config.json`).

Raven needs none of rook's hooks: RollRook gives it the runa-rt hooks itself, in its own workspace — Claude Code with `--setting-sources project` and `.claude/settings.json`, Codex with `--ignore-user-config` and `-c hooks.<Event>=…` on each `codex exec`, Antigravity in the workspace's `.agents/hooks.json` — each going through `rollrook-mail runa-hook`, which names the run by Raven's conversation. The agents Raven asks roost to start come through `spawn` like the others.

## Skills and memory

`rook-client event hook` reports what an agent does to skills and memory as the same events for every harness (`uses` and `updated` of a skill by its name, `wrote` of a memory with its `text`, `path` and `project`; see roost's resources), so roost and RollRook tell no harness from another. Each harness shows it differently:

| | Claude Code | Codex | Antigravity |
|---|---|---|---|
| A skill is used | `PreToolUse` of `Skill`; a `Bash` command naming its `SKILL.md` | the prompt names it as `$name`; a `Bash` command (also `shell`, `exec_command`) names its `SKILL.md`, as `cat` or `sed -n` read it | the prompt starts `/name`; `read_file` or `view_file` of its `SKILL.md`, or `run_command` naming it |
| A skill is updated | `Write`, `Edit`, `MultiEdit` or `NotebookEdit` of a file in its folder; a `Bash` command redirecting into one | `apply_patch` adding, updating or deleting a file in its folder, also a patch applied through the shell; a command redirecting (`>`, `>>`) or `tee`ing into one | `write_file`, `edit_file` (and the older `write_to_file`, `replace_file_content`, `multi_replace_file_content`) of a file in its folder; `run_command` redirecting into one |
| Memory is written | a write into `~/.claude/projects/<project>/memory/` | a write, as above, of an `AGENTS.md` or `AGENTS.override.md` | a write, as above, of a `GEMINI.md` or `AGENTS.md` |

A skill's folder is `<name>/` under a project's `.claude/skills` or `.agents/skills`, an account's (`~/.claude-<name>/skills`, `~/.agents/skills`, `$CODEX_HOME/skills` and its `.system`), `~/.gemini/config/skills` or `/etc/codex/skills`. A skill named in a prompt counts only when its `SKILL.md` is in one of the folders the harness finds skills in for the session: `.agents/skills` in the session's folder and each above it, then the account's. A path given relative is taken in the command's `workdir`, else the session's folder.

An instructions file is a memory named `<folder>/<file>` (`api/AGENTS.md`), its `project` the folder holding it as Claude Code names a project (`-srv-api`), and empty for one every project loads (`$CODEX_HOME/AGENTS.md`, `~/.gemini/GEMINI.md`). Deleting one reports nothing.

What the hooks cannot see goes unreported: a file a command writes some other way than a redirection or `tee` (`sed -i`, `cp`, a script; a `sed -i` of a `SKILL.md` counts as a use), a `SKILL.md` a command reads without naming it, the skills Codex's own tools list and read (`skills.read`), the memories Codex consolidates by itself under `$CODEX_HOME/memories`, and what Antigravity keeps in its knowledge base.

## Older installs

Until now rook merged its hooks into `~/.claude/settings.json`, each account folder's `~/.claude-<name>/settings.json`, and Codex's `~/.codex/hooks.json`, so every agent you started anywhere ran them, and a hook naming a tool rook had since renamed (`rook-playbook`) broke every prompt. `rook-hooks install` takes them back out of all of those, and of `$CLAUDE_CONFIG_DIR` and `$CODEX_HOME`'s: every hook whose command runs `~/.local/bin/rook-agent`, `rook-session`, `rook-cookbook`, `rook-playbook`, `rook-client` or `rook-music`, vibebox's `~/.local/bin/vbox-*`, or `rookrt hook` / `runa-rt hook`. Your own hooks, the groups and matchers they sit in, and every other key stay as they were; an event left with no hooks goes, and so does a `hooks` key left empty, and a Codex `hooks.json` left holding nothing. A file it changes is copied first to `<file>.rook-backup-<YYYYmmdd-HHMMSS>` beside it; a file holding nothing of rook's is not touched, so running it again changes nothing.

Agents that were running when setup took the hooks out read their settings again and stop running them: their panes keep the state they last showed, rook-link still sees them end, and once started again by rook (`resume`, or after a restart) they have rook's hooks again.
