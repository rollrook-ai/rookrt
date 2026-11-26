# RookLang

RookLang is the language a playbook's body is written in: the standing rules an agent keeps, what it does when something happens, and the procedures it follows, with their branches and loops in plain sight. rook runs the program, not the agent: it hands the agent one step at a time, asks it to judge each condition and say why, and keeps a log of every step and judgement. The same program runs in use mode, where rook carries it through, and under rook-gdb, where the user, or Raven, stops it at breakpoints and looks at how it got there. RookLang was called CawLang before it had a compiler, and rook-caw ran it.

A playbook keeps its name, its description and its skills as fields of its own; RookLang is its `source`. roost compiles the source with rookcc when the playbook is saved, refuses one rookcc refuses with every fault's line, column and code, and keeps the compiled program (`rookbin`) beside it, which rook runs, and the parsed `program`, which RollRook draws ([API](https://github.com/rollrook-ai/rollrook/blob/main/server/API.md#playbooks)). A playbook without a source keeps its `prompt`, injected as before.

The language is described in full at [rollrook.com/rooklang](https://rollrook.com/rooklang); rookcc's [diagnostics](https://github.com/rollrook-ai/rookcc/blob/main/docs/diagnostics.md) explain each fault it reports. This page is how rook runs it.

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

rookrt, the RookLang runtime, runs the program ([rookrt](https://github.com/rollrook-ai/rookrt), installed by `setup.sh` out of PATH at `~/.local/lib/rookrt/rookrt`, its commands reached through `rookrt`). The first time one of a session's hooks finds its pane following a playbook with a program, rook-client writes the program roost compiled beside the loaded playbook (`~/.local/state/rook/playbooks/<id>.rookbin`) and starts a run of it for the session (`rookrt run start`), noting it in `~/.local/state/rook/rookrt-runs/`; when the pane moves to another playbook it starts another, in the same mode. Every hook of the session then goes to the run (`rookrt hook`), and what it prints is merged into the hook's own output: the rules as context when a turn starts, and as the agent finishes a turn, the next step or question as the reason to keep going, beside any message held for it, with the playbook's warnings shown to the user (`systemMessage`). A prompt queues its `on prompt` handlers, a tool call its `on edit` and `on command` handlers, and a Stop takes the step the agent was on as done, runs what needs no agent and hands over what comes next. With nothing left the run is done until a handler is set off again. See rookrt's [hooks](https://github.com/rollrook-ai/rookrt/blob/main/docs/hooks.md) for each hook.

The agent answers a question with `rookrt answer yes --why "<reason>"` (`--item` for a list, `--text` for text, `--job <id>` in a subagent running a job), run from its own pane: rookrt finds the session from the pane the hooks saw it in. `rookrt status` shows where the run is.

Each run is an append-only event log under `~/.local/state/rookrt/runs/<run>/`: every input, step, judgement with its reason, command with what it printed, branch and loop round, in full. rook-link sends roost a short `program` event for each line, its number, kind, line, a few words and the run's status, from which roost keeps where the agent's program is (its `program` attribute) and RollRook shows it; the full texts stay on the machine. From the log a run can be replayed, inspected at any point, forked with another answer, and compared with another run (`rookrt context`, `fork`, `diff`).

Runs rook-caw started before rook moved to rookrt finish under rook-caw (`rook-caw-legacy`, its state still in `~/.local/state/rook/caw/`), and `rook-caw answer`, `status` and `debug` reach them; for anything else `rook-caw` hands the command to rookrt.

## rook-gdb

`rook-gdb start <playbook> --name <agent> --rook <rook> --cwd <dir> [--harness codex] [prompt]` starts a session on a rook under the debugger, as an agent named `<agent>`: its rook starts the harness with `ROOKRT_MODE=debug` (`ROOK_CAW_MODE=debug` is still read), and the playbook's program runs in debug mode. Every other command names that agent and goes through roost to the session's rook, which carries it out on the run and answers with what it shows:

| Command | Does |
|---|---|
| `rook-gdb inspect <agent>` | shows where the run is, each thread's frames and variables, what each waits on, the breakpoints and the latest events |
| `rook-gdb break <agent> <line>`, `break <agent> ask`, `break <agent> on <event> [pattern]` | stops the run before the statement on a line, at every `ask`, or when a handler of the event is set off |
| `rook-gdb watch <agent> <name>` | stops the run after the variable is written |
| `rook-gdb delete <agent> <id>`, `clear <agent> <line>`, `info <agent>` | removes a breakpoint by its id or those on a line, and lists them |
| `rook-gdb step <agent>`, `next <agent>`, `finish <agent>` | runs one statement, into calls or over them, or to the end of the frame, and stops again |
| `rook-gdb continue <agent>`, `pause <agent>` | goes on to the next breakpoint, or stops before the next statement |
| `rook-gdb backtrace <agent>`, `print <agent> <name>` | shows the frames, innermost first, or one variable |
| `rook-gdb set <agent> <name> <value>` | sets a variable the innermost frame can read there; the value is JSON, or text |
| `rook-gdb answer <agent> <value>` | answers the question the run waits on in the agent's place, as JSON: `true`, `["a", "b"]`, `"text"` |

`--job <id>` points `set`, `answer`, `backtrace` and `print` at a subagent's job. A run stopped at a breakpoint leaves the agent idle; stepping or going on hands it the next step by typing it into its pane. A person debugs any session, and `inspect` shows any run, debug or not; an agent, as Raven, only debugs a session started under rook-gdb, which roost tells from where its program last was (the agent's `program` attribute). rook-gdb's own program ([rollrook-ai/rook-gdb](https://github.com/rollrook-ai/rook-gdb)) speaks its debug protocol instead: each request goes through roost as a `caw` delivery with `command: "request"`, and the rook answers it with `rookrt debug-request`, typing a step the response hands the session's own agent into its pane. `rookrt debug <command>` runs the same commands on the rook's own machine, without roost, from the agent's pane or with `--session`.

## Names kept

The command is `rookrt` now, but these keep their rook names, since renaming them would strand what existing installs hold:

| Kept | Why |
|---|---|
| `rook`, a link to `rookrt` | prompts, scripts and habits that call it; it prints nothing extra |
| `rook-client`, `rook-link`, `rook-playbook`, `rook-hooks`, `rook-gdb` | the hooks already registered in each harness's settings, the rook-link service registered with launchd or systemd, and Raven's instructions call them by these paths |
| `rook-caw` | prompts of runs that predate rookrt tell the agent to answer with it |
| `~/.config/rook/`, `~/.local/state/rook/` | the connection, the rook's name, the event queue, the pane records and loaded playbooks live there |
| the tmux options `@rook-playbook-pane`, `@rook-session` | panes and sessions already running carry them |
| `ROOK_AGENT_ID`, `ROOK_LAUNCH`, `ROOK_CAW_MODE` (read beside `ROOKRT_MODE`) | sessions already started carry them in their environment |
| `[rook job jN of playbook P]`, "rook hands you the playbook's next step" | the marks and words rookrt's prompts share with rook-caw's, which subagents already running look for |
| `rook message`, `rook team send` in the footers of agents' messages | roost, RollRook and rook-link frame them alike, and `rook` still runs them |

rookrt's own state is new and lives under `~/.local/state/rookrt/`.
