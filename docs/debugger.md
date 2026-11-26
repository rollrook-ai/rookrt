# The debugger core

rookrt carries out the debugger's commands on a run in the same process (`rookrt debug --session S <command>` or `--run R`), and serves them as the debug protocol rook-gdb speaks, which is shaped like the Debug Adapter Protocol: `rookrt debug-serve` on a unix socket per run (`debug/<hash>.sock` in the state directory, or `--socket`), and `rookrt debug-request --json '<request>'` one request at a time, which is what a relay through roost calls. The protocol, its mapping onto DAP and its requests are in rook-gdb's [docs/protocol.md](https://github.com/rollrook-ai/rook-gdb/blob/main/docs/protocol.md); the code is `crates/rookrt-debug`. Commands that change the run are inputs and are written to its log, so a debugging session replays like any other; `inspect`, `info`, `backtrace` and `print` only read. Changing commands need a run in debug mode (`rookrt run start --mode debug`, or `ROOKRT_MODE=debug` or `ROOK_CAW_MODE=debug` in the environment); reading ones work on any run.

A run started in debug mode **stops at entry**: before its first statement, before the `on start` handlers and the start task, it is `paused` with reason `entry` (DAP's `stopped` with reason `entry`), so breakpoints can be set before anything runs. The agent's turns end with nothing handed while it is stopped; `continue` goes on to the first breakpoint, `step` to the first statement (an `on start` handler's, else the start task's), and a breakpoint on the start task's first line still stops it. `rookrt run start --no-stop-on-entry`, or `ROOKRT_STOP_ON_ENTRY=0` (`false`, `no`) in the environment, runs straight on; a DAP client's `attach` with `stopOnEntry: false` goes on with a run stopped at entry as `continue` would, handing back the instruction. The choice is the `start` input's `stop_on_entry`, so a replay and a fork stop as the run did; runs from before it do not stop.

| Command | Does | Maps onto rookbin |
|---|---|---|
| `break LINE` | stops before the statements on a line | `SourceMap::statements_on_line`: the run stops when a frame's `pc` reaches one of their `entries` (a loop's head stops each round) |
| `break ask` | stops before every question | before any `ask` instruction |
| `break on EVENT [PATTERN]` | stops before a handler's first instruction when an event sets it off; PATTERN is a glob on the subject, or the handler's own pattern | instruction 0 of the handler's function, as the frame is pushed |
| `watch NAME` | stops after an instruction writes a variable of that name, in any frame | the slot's name from the source map's locals just past the writing instruction |
| `delete ID`, `clear LINE`, `info` | removes a breakpoint, those on a line; lists them | |
| `step` | goes on to the next statement anywhere, into calls and handlers | the next `pc` for which `is_statement_entry` holds |
| `next` | goes on to the next statement of this frame or one below it | the same, at a stack no deeper than when it began |
| `finish` | goes on until the current frame is popped | the first instruction run at a shallower stack |
| `continue` | goes on to the next breakpoint | |
| `pause` | stops at the next statement, once the step in hand is done | |
| `set NAME VALUE [--job J]` | gives a variable of the innermost frame a value: JSON (`"2.4.1"`, `["a"]`, `true`) or bare text | `locals_at(pc)` names the slot |
| `answer VALUE [--why W] [--job J]` | answers the pending question in the agent's place | the pending `ask`'s `dest` is written as the agent's turn ends |
| `inspect` | the run: status, every thread's frames with their variables, what each waits on, breakpoints, stepping, where it stopped, jobs, its last 40 events | |
| `backtrace [--job J]` | the frames, innermost first, each with its function, line and variables | frames give `(function, pc)`, `span_of(pc)` the line |
| `print NAME [--job J]` | one variable of the innermost frame, a global, `error`, `subject`, `agent.model` or `agent.harness` | |

A run stops before the instruction it names, with no step handed: the agent ends its turn and waits. Going on (`continue`, `step`, `next`, `finish`) prints, as `instruction`, what the run now hands the agent, which rook-link types into its pane, as rook-caw's `continue` did; `thread` and `job` say whose it is. A run going on from a stop does not stop at the same place again before it has run something. A thread stopped inside a subagent's job stops the whole run; going on resumes that thread. If the agent's turn ends while the run is stopped, the step it was on is taken as done.
