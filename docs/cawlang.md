# CawLang

CawLang is the language a playbook's body is written in: the standing rules an agent keeps, what it does when something happens, and the procedures it follows, with their branches and loops in plain sight. rook runs the program, not the agent: it hands the agent one step at a time, asks it to judge each condition and say why, and keeps a trace of every step and judgement. The same program runs in use mode, where rook carries it through, and under rook-gdb, where the user, or Raven, stops it at breakpoints and looks at how it got there.

A playbook keeps its name, its description and its skills as fields of its own; CawLang is its `source`. roost parses the source when the playbook is saved, refuses one that does not parse with the line and column of the fault, and keeps the parsed `program` beside it, which rook runs and Rookery shows. A playbook without a source keeps its `prompt`, injected as before.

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

## Lines and blocks

A program is a sequence of lines. A line that is blank, or whose first character after its indentation is `#`, is ignored. A statement that opens a block (`on`, `task`, `if`, `elif`, `else`, `for`, `while`) is followed by its body, indented further than the statement; the body ends where a line comes back to the statement's indentation or less. Indentation is spaces only; any consistent depth works, two spaces by convention. A tab in the indentation is an error.

## Text

Text is written in double quotes, in any language: `"复现出来了吗？"`, `"Did it reproduce?"`. Inside it, `\"`, `\\`, `\n`, `\t`, `\{` and `\}` stand for themselves. Text longer than a line goes between triple quotes, starting on the statement's line; its lines are taken with their common indentation removed:

```
rule """
  Before touching the dark library, read maintain_docs/repo_hierarchy.md
  and release_process.md.
  """
```

`{name}` in text is replaced by the value of the variable `name` when the step runs, and `{name.field}` by one of its fields: `{audit.out}`. A name that is not set when the step runs is an error in the trace, and the text keeps `{name}`.

## Top-level statements

| Statement | Meaning |
|---|---|
| `rule <text>` | a standing rule, told to the agent once a session, as it starts or at its first prompt, and again whenever it starts over, as after its context is compacted |
| `on <event> [<pattern>] [if <condition>]` | a handler: when the event happens, and the condition holds, its body runs |
| `task <name>` | a procedure, run by `start`, by `run` from another block, or by the user |
| `start <name>` | the task run as the playbook is loaded into a session; at most one |
| `let <name> = <text or list>` | a constant every block can read |

A name is letters, digits, `_` and `-`, starting with a letter or `_`.

### Events

| Event | Happens |
|---|---|
| `on start` | as the playbook is loaded into a session, before the `start` task |
| `on edit <glob>` | after the agent writes or edits a file whose path, relative to the project, matches the glob (`*` within a directory, `**` across them) |
| `on command <glob>` | after the agent runs a shell command matching the glob |
| `on prompt [<text>]` | as the user's prompt arrives, if it contains the text when one is given |
| `on idle` | when the agent finishes a turn with no step of the program waiting |

A handler's body runs between the agent's turns, never inside one. While a task is running, a handler that fires runs before the task's next step, then the task goes on.

## Statements in a block

| Statement | Meaning |
|---|---|
| `do <text>` | the agent's next step: rook hands it the text, and the step ends when the agent finishes its turn |
| `let <name> = <value>` | sets a variable for the rest of the block and the blocks inside it |
| `if <condition>` / `elif <condition>` / `else` | runs the first body whose condition holds |
| `for <name> in <list>` | runs its body once for each item, the item in `<name>` |
| `while <condition> [max <n>]` | runs its body while the condition holds, at most `n` times (100 when not given) |
| `run <task>` | runs a task, then comes back |
| `break` / `continue` | leaves the innermost loop, or goes on to its next round |
| `stop` | ends the task, or the handler, it is in |

### Values

| Value | Is |
|---|---|
| `"text"` | text |
| `["a", "b"]` | a list of text |
| `ask <question>` | yes or no, as the agent judges it, with its reason |
| `ask list <question>` | a list of text the agent gives, with its reason |
| `ask text <question>` | text the agent gives, with its reason |
| `sh <command>` | a command rook runs in the project, without the agent: the result's `ok` is whether it exited 0, `out` what it printed, `code` its exit status |
| `<name>`, `<name>.<field>` | a variable, or one of its fields |

An `ask` is a step of its own: rook hands the agent the question, and the agent answers with `rook-caw answer` (`yes` or `no`, `--item` for each item of a list or `--none`, `--text`, and always `--why`), which records the answer and the reason the trace and the debugger show. A question left unanswered is asked again at each of the agent's next three turns, then the run stops on an error. A `sh` command runs as the agent's user in the project's directory, with a time limit of ten minutes.

### Conditions

A condition is any of these, combined with `not`, `and`, `or` and parentheses, `not` binding tightest:

| Condition | Holds when |
|---|---|
| `ask <question>` | the agent answers yes |
| `sh <command>` | the command exits 0 |
| `sh <command> contains <text>` | what it prints contains the text |
| `<value>` | a yes answer, a command that exited 0, text or a list that is not empty |
| `<value> is empty` | text or a list that is empty |
| `<value> == <text>`, `<value> != <text>` | the value's text is, or is not, the text |
| `<value> contains <text>` | the value's text, or one of its items, contains the text |
| `true`, `false` | always, never |

## Running a program

In use mode, rook keeps where the program is and its variables for each session (`rook-caw`, `~/.local/state/rook/caw/`), started the first time one of the session's hooks finds its pane following a playbook with a program, and begun again when the pane moves to another. The session's hooks move it on: a prompt queues its `on prompt` handlers, a tool call its `on edit` and `on command` handlers, and as the agent finishes a turn its Stop hook takes the step it was on as done, runs what needs no agent, a handler due before the task's next statement, and hands the agent the next step or question as the reason to keep going, beside any message held for it. With nothing left the run is done until a handler is set off again. Every step, judgement, answer with its reason, command with what it printed, branch taken and loop round is a line of the session's trace file and a `caw` event on roost, which Rookery and Raven read; `rook-caw status` shows where the run is. Under rook-gdb the same run stops at breakpoints, on a line, on every `ask`, or on an event, and shows where it is, its variables, and every judgement with its reason; it steps, continues, and lets the user, or Raven, set a variable or override a judgement.

## rook-gdb

`rook-gdb start <playbook> --rook <rook> --cwd <dir> [--harness codex] [prompt]` starts a session on a rook under the debugger: its rook starts the harness with `ROOK_CAW_MODE=debug`, and the playbook's program runs in debug mode. Every other command names the session and goes through roost to the session's rook, which carries it out on the run and answers with what it shows:

| Command | Does |
|---|---|
| `rook-gdb inspect <agent>` | shows where the run is, each frame's variables, what it waits on, its breakpoints and its latest trace |
| `rook-gdb break <agent> <line>`, `clear <agent> <line>` | sets or clears a breakpoint: the run stops before the statement on that line |
| `rook-gdb step <agent>` | runs one statement and stops again |
| `rook-gdb continue <agent>` | goes on to the next breakpoint |
| `rook-gdb pause <agent>` | stops before the next statement |
| `rook-gdb set <agent> <name> <value>` | sets a variable in the innermost frame; the value is JSON, or text |
| `rook-gdb answer <agent> <value>` | answers the question the run waits on in the agent's place, as JSON: `true`, `["a", "b"]`, `"text"` |

A run stopped at a breakpoint leaves the agent idle; stepping or going on hands it the next step by typing it into its pane. A person debugs any session, and `inspect` shows any run, debug or not; an agent, as Raven, only debugs a session started under rook-gdb, which roost tells from where its program last was (the agent's `caw` attribute). `rook-caw debug <session> <command>` runs the same commands on the rook's own machine, without roost.

