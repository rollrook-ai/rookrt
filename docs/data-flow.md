# Data flow: context, fork and diff

Because a run is its event log, everything it knew and did at any point can be read back: what each frame's variables held, what the agent had been told, what it answered and why, what each command printed. From any point a run can be forked with a different judgement and carried on, and two runs can be laid side by side to see where they parted and what came of it. The types are in `crates/rookrt-core/src/dataflow.rs`, `fork.rs` and `diff.rs`.

## Points

A point names a place in a run's history:

| Point | Command line | Is |
|---|---|---|
| an event | `--seq N` | just after event N |
| an instruction | `--at FUNCTION:PC` or `--at FUNCTION:PC#HIT` | just after the first (or HIT-th) event that happened at that instruction; FUNCTION is a function's id or its name (`release.check`) |
| the end | (neither) | after the last event |

"Just after event N" is the run's state once the instruction that wrote event N has finished: after a `let`'s `slot_written` the slot holds its value and `pc` is past the `let`; after a `told` the thread waits on the agent. The run is rebuilt by replaying its log to there; no command runs again.

## Context

`rookrt context --run R [--seq N | --at F:PC#HIT]`, or `DataFlow::context_at`, gives:

| Field | Holds |
|---|---|
| `seq`, `at_ms`, `location`, `line` | the point, when its input arrived, and where it happened |
| `status` | where the run stood |
| `threads` | for the session's agent and each subagent: every frame (function, line, `pc`, error, subject, ending) with its `variables` by name, the names the source map says can be read at its `pc`; and what the thread waited on |
| `globals` | the program's globals |
| `harness`, `model` | the agent facts `agent.harness` and `agent.model` read |
| `told` | everything handed to the agent so far, in order: each step, question, reminder, wait, subagent start and the rules, with the program's text and the whole prompt |
| `answers` | each answer with its question, form, reason and who gave it (the agent, the debugger, a fork) |
| `commands` | each `sh` with what it printed, its status and how long it ran |
| `warnings`, `errors` | `warn` texts; `fail` reasons, runtime errors and a run that gave up |

## Fork

`rookrt fork --run R --seq N (--answer JSON [--why W] | --set NAME=VALUE [--job J]) [--session S] [--run-id ID]`, or `DataFlow::fork`, makes a new run of the same program that is where the parent was at the point, changes one thing, and goes on.

* **Another answer.** Event N must be an `answer` input, or a debugger `answer`. The fork is fed every input of the parent before it, then given the new answer in its place, with `by: fork` and the reason given. Like the parent there, it then waits for the agent to end its turn, and from then on goes its own way: the next step it hands is the one the new answer leads to. A debugger answer given at a stop before the question was put to the agent (see [debugger.md](debugger.md)) has no turn to wait for: the fork, stopped there as the parent was, takes the new answer and goes on as `continue` would, handing back its next step (or stopping at the next breakpoint the parent had set).
* **Another variable.** The fork is fed the parent's inputs up to the one during which event N was written, and stops just after N (`paused`, reason `fork`), mid-turn if that is where N is. The variable is set in the innermost frame of the thread (the session's agent's, or the job's with `--job`), as the debugger's `set` does, and the run is moved on as `continue` would move it, handing back its next step (`instruction`).
* **Nothing.** As for a variable, with no change: a copy of the run up to N.

While being fed, the fork's commands get the results the parent's log recorded; once it goes its own way, commands run for real. The fork's own log is complete on its own: its `start` input carries `fork` (`parent_run`, `parent_seq`, `pause_at`, `change`), its run id and its session; then come the copied inputs and the change. Replaying it gives the fork back, like any run. A fork given `--session` becomes the run that session's hooks drive; without one it is driven with `--run`, and its questions name the run (`rookrt answer --run ID …`).

Because the fork's events carry the same numbers as the parent's up to the point, `context` and `diff` line the two up event by event.

## Diff

`rookrt diff RUN_A RUN_B`, or `RunDiff::between`, compares two runs' data flow. Events are compared by what they record and where (thread, frame, function, instruction), not by their numbers or times; the `start` inputs are not compared, since a fork's names its parent, and `told` events are compared by kind and the program's text, not by the prompts around it, which name each run's own session.

| Field | Holds |
|---|---|
| `common_events` | how many events the runs share before they part |
| `divergence` | the first event that differs, on each side (`null` on a side whose log ended there); `null` when neither differs |
| `told`, `answers`, `commands` | each side's records from the point they parted on |
| `variables` | each variable that ends up different, by thread, frame depth and function: its value on each side, `null` where it is not set |
| `status` | where each run stands |
| `time_ms` | how long each ran after they parted, from the first differing event to its last |
| `total_ms` | each run's whole span; a fork's includes its parent's time up to the fork |
| `tokens` | the tokens each run's turns used, summed, when the harness reported them; `null` otherwise. read from the session's transcript at each `Stop` ([hooks.md](hooks.md#tokens)) |

## For the site

The same material, for readers of the RookLang docs: a run keeps a trace from which `rook-gdb` (and the app) can show the context at any step: the variables, every step the agent was told, every judgement with its reason and every command's output; and a run can be forked at a judgement, answered the other way, and compared with the original, to see what that judgement decided.
