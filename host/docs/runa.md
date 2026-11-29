# Runa

Runa is the language a playbook's body is written in: the standing rules an agent keeps, what it does when something happens, and the procedures it follows, with their branches and loops in plain sight. rook runs the program, not the agent: it hands the agent one step at a time, asks it to judge each condition and say why, and keeps a log of every step and judgement. The same program runs in use mode, where rook carries it through, and under rook-gdb, where the user, or Raven, stops it at breakpoints and looks at how it got there. Runa was called RookLang before, and CawLang before that, when it had no compiler yet and rook-caw ran it.

A playbook keeps its name, its description and its skills as fields of its own; Runa is its `source`. roost compiles the source with rookcc when the playbook is saved, refuses one rookcc refuses with every fault's line, column and code, and keeps the compiled program (`rookbin`) beside it, which rook runs, and the parsed `program`, which RollRook draws ([API](https://github.com/rollrook-ai/rollrook/blob/main/server/API.md#playbooks)). A playbook without a source keeps its `prompt`, injected as before.

The language is described in full at [rollrook.com/runa](https://rollrook.com/runa); rookcc's [diagnostics](https://github.com/rollrook-ai/rookcc/blob/main/docs/diagnostics.md) explain each fault it reports. This page is how rook runs it.

## A first look

```
rule "Talk to the user in Chinese; write issue comments and commit messages in English."
rule "Never force-push."

on edit "third_parties/G-Watch-dark/**"
  let audit = sh "python3 scripts/audit_dark_so.py build_scripts/build/latest.so"
  if not audit.ok
    do "The audit of the dark library failed:\n{audit.out}\nFix it before going on."

task fix-issues
  let issues = ask list "Which issues are open in G-Watch and G-Watch-rocm without the dont-fix-now label?"
  for issue in issues
    do "Reproduce {issue} with the matching skill."
    if ask "Did it reproduce?"
      do "Fix {issue}, verify it, then commit and push."
    else
      do "Note the driver and CUPTI versions for {issue}; you will report them at the end."

start fix-issues
```

## Running a program

rookrt, the Runa runtime, runs the program ([rookrt](https://github.com/rollrook-ai/rookrt), installed by `setup.sh` out of PATH at `~/.local/lib/rookrt/rookrt`, its commands reached through `rookrt`). The first time one of a session's hooks finds its pane following a playbook with a program, rook-client writes the program roost compiled beside the loaded playbook (`~/.local/state/rook/playbooks/<id>.rookbin`) and starts a run of it for the session (`rookrt run start`), noting it in `~/.local/state/rook/rookrt-runs/`; when the pane moves to another playbook it starts another, in the same mode. Every hook of the session then goes to the run (`rookrt hook`), and what it prints is merged into the hook's own output: the rules as context when a turn starts, and as the agent finishes a turn, the next step or question as the reason to keep going, beside any message held for it, with the playbook's warnings shown to the user (`systemMessage`). A prompt queues its `on prompt` handlers, a tool call its `on edit` and `on command` handlers, and a Stop takes the step the agent was on as done, runs what needs no agent and hands over what comes next. With nothing left the run is done until a handler is set off again. See rookrt's [hooks](https://github.com/rollrook-ai/rookrt/blob/main/docs/hooks.md) for each hook.

The agent answers a question with `rookrt answer yes --why "<reason>"` (`--item` for a list, `--text` for text, `--job <id>` in a subagent running a job), run from its own pane: rookrt finds the session from the pane the hooks saw it in. `rookrt status` shows where the run is.

Each run is an append-only event log under `~/.local/state/rookrt/runs/<run>/`: every input, step, judgement with its reason, command with what it printed, branch and loop round, in full. rook-link sends roost a short `program` event for each line, its number, kind, line, a few words and the run's status, from which roost keeps where the agent's program is (its `program` attribute) and RollRook shows it; the full texts stay on the machine. From the log a run can be replayed, inspected at any point, forked with another answer, and compared with another run (`rookrt context`, `fork`, `diff`).

Runs rook-caw started before rook moved to rookrt finish under rook-caw (`rook-caw-legacy`, its state still in `~/.local/state/rook/caw/`), and `rook-caw answer`, `status` and `debug` reach them; for anything else `rook-caw` hands the command to rookrt.

## rook-gdb

rook-gdb, the Runa debugger ([rollrook-ai/rook-gdb](https://github.com/rollrook-ai/rook-gdb), installed by `setup.sh` as `~/.local/bin/rook-gdb`), stops a run where you ask, shows where it is and what it knows, changes it, and forks it at a judgement; see its [commands](https://github.com/rollrook-ai/rook-gdb/blob/main/docs/commands.md). It debugs a run on this machine through `rookrt debug-request` or `rookrt debug-serve`, and one on another rook through roost: each request of its [protocol](https://github.com/rollrook-ai/rook-gdb/blob/main/docs/protocol.md) goes to the agent's rook as a `caw` delivery with `command: "request"`, which rook-link answers with `rookrt debug-request`, typing a step the response hands the session's own agent into its pane. An `agentAsk` request, which asks a copy of the agent a question and takes as long as the copy takes to answer, runs beside rook-link's loop instead: the rook reports the delivery `waiting` ("asking a copy of the agent") while `rookrt debug-request` runs in the background, then delivered with the exchange, or failed with why; nothing is typed into the agent's pane, and one still under way when rook-link restarts fails rather than stay open.

`rook-gdb start <playbook> --name <agent> --rook <rook> --cwd <dir> [--harness codex] [prompt]` starts a session on a rook under the debugger: its rook starts the harness with `ROOKRT_MODE=debug` (`ROOK_CAW_MODE=debug` is still read), the playbook's program runs in debug mode, stopped at entry before its first statement until the debugger goes on, and roost names the agent `<agent>`. With `--no-stop-on-entry` the spawn carries `stop_on_entry: false` and the rook adds `ROOKRT_STOP_ON_ENTRY=0`, so the program runs straight on. Each `--arg NAME=VALUE` (repeatable) gives a parameter of the task the playbook starts a value, as text: the spawn carries them as `args`, a JSON object, and the rook adds `ROOKRT_ARGS=<that JSON>`, which `rookrt run start` reads when it is given no `--args`. `rook-client propose spawn --playbook P --arg NAME=VALUE` proposes the same for a session in use. A person debugs any session; an agent, as Raven, only one started under rook-gdb, which roost tells from where its program last was (the agent's `program` attribute).

`rook-client gdb <command> <agent> [args]` is the fallback for a machine without rook-gdb, and what Raven, which has only rook-client, uses: it sends rook-gdb's earlier commands (`inspect`, `break`, `watch`, `delete`, `clear`, `step`, `next`, `finish`, `continue`, `pause`, `backtrace`, `print`, `set`, `answer`, `info`, with `--job` for a subagent's thread) through roost the same way, and the rook runs them with `rookrt debug`. `rookrt debug <command>` runs those on the rook's own machine, from the agent's pane or with `--session`.

## Names kept

The command is `rookrt` now, but these keep their rook names, since renaming them would strand what existing installs hold:

| Kept | Why |
|---|---|
| `rook`, a link to `rookrt` | prompts, scripts and habits that call it; it prints nothing extra |
| `rook-client`, `rook-link`, `rook-playbook`, `rook-hooks` | the hooks already registered in each harness's settings, the rook-link service registered with launchd or systemd, and Raven's instructions call them by these paths |
| `rook-caw` | prompts of runs that predate rookrt tell the agent to answer with it |
| `~/.config/rook/`, `~/.local/state/rook/` | the connection, the rook's name, the event queue, the pane records and loaded playbooks live there |
| the tmux options `@rook-playbook-pane`, `@rook-session` | panes and sessions already running carry them |
| `ROOK_AGENT_ID`, `ROOK_LAUNCH`, `ROOK_CAW_MODE` (read beside `ROOKRT_MODE`) | sessions already started carry them in their environment |
| `[rook job jN of playbook P]`, "rook hands you the playbook's next step" | the marks and words rookrt's prompts share with rook-caw's, which subagents already running look for |
| `rook message`, `rook team send` in the footers of agents' messages | roost, RollRook and rook-link frame them alike, and `rook` still runs them |

rookrt's own state is new and lives under `~/.local/state/rookrt/`.
