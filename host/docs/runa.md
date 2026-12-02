# Runa

Runa is the language a cookbook's body is written in: the standing rules an agent keeps, what it does when something happens, and the procedures it follows, with their branches and loops in plain sight. rook runs the program, not the agent: it hands the agent one step at a time, asks it to judge each condition and say why, and keeps a log of every step and judgement. The same program runs in use mode, where rook carries it through, and under runa-gdb, where the user, or Raven, stops it at breakpoints and looks at how it got there. Runa was called RookLang before, and CawLang before that, when it had no compiler yet and rook-caw ran it.

A cookbook keeps its name, its description and its skills as fields of its own; Runa is its `source`. roost compiles the source with runa-cc when the cookbook is saved, refuses one runa-cc refuses with every fault's line, column and code, and keeps the compiled program (`runa-bin`) beside it, which rook runs, and the parsed `program`, which RollRook draws ([API](https://github.com/rollrook-ai/rollrook/blob/main/server/API.md#cookbooks)). A cookbook without a source keeps its `prompt`, injected as before.

The language is described in full at [rollrook.com/runa](https://rollrook.com/runa); runa-cc's [diagnostics](https://github.com/rollrook-ai/runa-cc/blob/main/docs/diagnostics.md) explain each fault it reports. This page is how rook runs it.

## A first look

```python
from runa import Ask, AskList, Do, OnEdit, Rule, Sh, Start

Rule("Talk to the user in Chinese; write issue comments and commit messages in English.")
Rule("Never force-push.")

@OnEdit("third_parties/G-Watch-dark/**")
def audit_dark_library():
    audit = Sh("python3 scripts/audit_dark_so.py build_scripts/build/latest.so")
    if not audit.ok:
        Do(f"The audit of the dark library failed:\n{audit.out}\nFix it before going on.")

def fix_issues():
    issues = AskList("Which issues are open in G-Watch and G-Watch-rocm without the dont-fix-now label?")
    for issue in issues:
        Do(f"Reproduce {issue} with the matching skill.")
        if Ask("Did it reproduce?"):
            Do(f"Fix {issue}, verify it, then commit and push.")
        else:
            Do(f"Note the driver and CUPTI versions for {issue}; you will report them at the end.")

Start(fix_issues)
```

## Running a program

runa-rt, the Runa runtime, runs the program ([runa-rt](https://github.com/rollrook-ai/runa-rt), installed by `setup.sh` out of PATH at `~/.local/lib/runa-rt/runa-rt`, its commands reached through `runa-rt`). The first time one of a session's hooks finds its pane following a cookbook with a program, rook-client writes the program roost compiled beside the loaded cookbook (`~/.local/state/rook/cookbooks/<id>.runabin`) and starts a run of it for the session (`runa-rt run start`), noting it in `~/.local/state/rook/runa-rt-runs/`; when the pane moves to another cookbook it starts another, in the same mode. Every hook of the session then goes to the run (`runa-rt hook`), and what it prints is merged into the hook's own output: the rules as context when a turn starts, and as the agent finishes a turn, the next step or question as the reason to keep going, beside any message held for it, with the cookbook's warnings shown to the user (`systemMessage`). A prompt queues its `@OnPrompt` handlers, a tool call its `@OnEdit` and `@OnCommand` handlers, and a Stop takes the step the agent was on as done, runs what needs no agent and hands over what comes next. With nothing left the run is done until a handler is set off again. See runa-rt's [hooks](https://github.com/rollrook-ai/runa-rt/blob/main/docs/hooks.md) for each hook.

Every run has a prompt, the words it starts from, which the program reads as `prompt`. A session started from a spawn that installs a cookbook has its first prompt as the run's prompt, or the spawn's own `prompt` when it gives one: rook-link starts the harness with it in `RUNA_RT_PROMPT`, and the first prompt is still typed as the harness starts. That goes to the session's first run alone; a run started later, when the pane takes another cookbook, and a run of a session started any other way, take the first prompt the user submits before the run begins, which runa-rt reads in the `UserPromptSubmit` hook. The agent is then told the cookbook leads from those words, so it waits for the first step rather than starting on them, and a program that never reads `prompt` has the agent told the words once ([runa-rt's hooks](https://github.com/rollrook-ai/runa-rt/blob/main/docs/hooks.md#the-runs-prompt)). `runa-rt status` shows the prompt.

The agent answers a question with `runa-rt answer yes --why "<reason>"` (or `no`), `--item` repeated for a list (`--none` for none), `--text` for text, `--choice` for one of a choice's options, `--window <number>` for a window picked from a numbered list or `--app` and `--title` for one on screen (`--none` when none fits), and `--job <id>` in a subagent running a job, run from its own pane: runa-rt finds the session from the pane the hooks saw it in. A choice answered with none of its options is asked again, and a question left unanswered after three reminders raises a failure ([runa-rt's hooks](https://github.com/rollrook-ai/runa-rt/blob/main/docs/hooks.md#what-the-agent-is-told)). `runa-rt status` shows where the run is.

Failures propagate as in Python: one no `try` catches ends its task, running its defers, and is raised again at the call in the task that called it, up to the start task or a handler, where it fails the run; a job's failure stays with its job, raised where its result is read.

Each run is an append-only event log under `~/.local/state/runa-rt/runs/<run>/`: every input, step, judgement with its reason, command with what it printed, branch and loop round, in full. rook-link sends roost a short `program` event for each line, its number, kind, line, a few words and the run's status, from which roost keeps where the agent's program is (its `program` attribute) and RollRook shows it; the full texts stay on the machine. From the log a run can be replayed, inspected at any point, forked with another answer, and compared with another run (`runa-rt context`, `fork`, `diff`).

Runs rook-caw started before rook moved to runa-rt finish under rook-caw (`rook-caw-legacy`, its state still in `~/.local/state/rook/caw/`), and `rook-caw answer`, `status` and `debug` reach them; for anything else `rook-caw` hands the command to runa-rt.

## runa-gdb

runa-gdb, the Runa debugger ([rollrook-ai/runa-gdb](https://github.com/rollrook-ai/runa-gdb), installed by `setup.sh` as `~/.local/bin/runa-gdb`), stops a run where you ask, shows where it is and what it knows, changes it, and forks it at a judgement; see its [commands](https://github.com/rollrook-ai/runa-gdb/blob/main/docs/commands.md). It debugs a run on this machine through `runa-rt debug-request` or `runa-rt debug-serve`, and one on another rook through roost: each request of its [protocol](https://github.com/rollrook-ai/runa-gdb/blob/main/docs/protocol.md) goes to the agent's rook as a `caw` delivery with `command: "request"`, which rook-link answers with `runa-rt debug-request`, typing a step the response hands the session's own agent into its pane. An `agentAsk` request, which asks a copy of the agent a question and takes as long as the copy takes to answer, runs beside rook-link's loop instead: the rook reports the delivery `waiting` ("asking a copy of the agent") while `runa-rt debug-request` runs in the background, then delivered with the exchange, or failed with why; nothing is typed into the agent's pane, and one still under way when rook-link restarts fails rather than stay open.

`runa-gdb start <cookbook> --name <agent> --rook <rook> --cwd <dir> [--harness codex|agy] [prompt]` starts a session on a rook under the debugger: its rook starts the harness with `RUNA_RT_MODE=debug` (`ROOK_CAW_MODE=debug` is still read), the cookbook's program runs in debug mode, stopped at entry before its first statement until the debugger goes on, and roost names the agent `<agent>`. With `--no-stop-on-entry` the spawn carries `stop_on_entry: false` and the rook adds `RUNA_RT_STOP_ON_ENTRY=0`, so the program runs straight on. Each `--arg NAME=VALUE` (repeatable) gives a parameter of the task the cookbook starts a value, as text, which runa-rt reads by the parameter's annotation as the run starts: the spawn carries them as `args`, a JSON object, and the rook adds `RUNA_RT_ARGS=<that JSON>`, which `runa-rt run start` reads when it is given no `--args`. `--prompt TEXT` gives the run its prompt apart from the first prompt (the spawn's `prompt`, which the rook hands over as `RUNA_RT_PROMPT`); without it the first prompt is the run's. While the run is stopped at entry, `runa-gdb prompt <agent> TEXT` changes it. `rook-client propose spawn --cookbook P --arg NAME=VALUE` proposes the same for a session in use. A person debugs any session; an agent, as Raven, only one started under runa-gdb, which roost tells from where its program last was (the agent's `program` attribute).

`rook-client gdb <command> <agent> [args]` is the fallback for a machine without runa-gdb, and what Raven, which has only rook-client, uses: it sends runa-gdb's earlier commands (`inspect`, `break`, `watch`, `delete`, `clear`, `step`, `next`, `finish`, `continue`, `pause`, `backtrace`, `print`, `set`, `answer`, `info`, `prompt`, with `--job` for a subagent's thread; `start` takes `--prompt` as runa-gdb's does) through roost the same way, and the rook runs them with `runa-rt debug`. `runa-rt debug <command>` runs those on the rook's own machine, from the agent's pane or with `--session`.

## Names kept

The command is `runa-rt` now, but these keep their rook names, since renaming them would strand what existing installs hold:

| Kept | Why |
|---|---|
| `rook`, a link to `runa-rt` | prompts, scripts and habits that call it; it prints nothing extra |
| `rook-client`, `rook-link`, `rook-cookbook`, `rook-hooks` | rook's hook files, the hooks agents already running started with, the rook-link service registered with launchd or systemd, and Raven's instructions call them by these paths |
| `rook-caw` | prompts of runs that predate runa-rt tell the agent to answer with it |
| `~/.config/rook/`, `~/.local/state/rook/` | the connection, the rook's name, the event queue, the pane records and loaded cookbooks live there |
| the tmux options `@rook-cookbook-pane`, `@rook-session` | panes and sessions already running carry them |
| `ROOK_AGENT_ID`, `ROOK_LAUNCH`, `ROOK_CAW_MODE` (read beside `RUNA_RT_MODE`) | sessions already started carry them in their environment |
| `[rook job jN of cookbook P]`, "rook hands you the cookbook's next step" | the marks and words runa-rt's prompts share with rook-caw's, which subagents already running look for |
| `rook message`, `rook team send` in the footers of agents' messages | roost, RollRook and rook-link frame them alike, and `rook` still runs them |

runa-rt's own state is new and lives under `~/.local/state/runa-rt/`.
