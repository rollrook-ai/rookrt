# The event log, version 2

Every run is an append-only log of events, `runs/<run>/events.jsonl` under the state directory, one JSON object a line. The log is the run's source of truth: it holds every input that moved the run (the start, each hook, each answer, each debugger command) and every effect those inputs had. Feeding the inputs again, in order, to a run of the same runa-bin gives back the same events and the same state; `state.json` ([state.md](state.md)) is only a snapshot that saves replaying the whole log. The Rust types are `Event`, `EventBody` and `Input` in `crates/runa-rt-core/src/event.rs`.

## A line

```json
{"seq":6,"at_ms":1795685881653,"thread":0,
 "location":{"frame":1,"function":0,"pc":1,"span":{"start":{"line":3,"column":6,"offset":40},"end":{"line":3,"column":30,"offset":64}},"file":"release.runa"},
 "kind":"told","what":"question","text":"Do the tests pass?","prompt":"[cookbook r, line 3] Judge this, …"}
```

| Field | Is |
|---|---|
| `seq` | the event's number in its run, from 1, with no gaps |
| `at_ms` | when the input it came from arrived, in milliseconds since the Unix epoch; every event an input causes carries that input's time |
| `thread` | the agent it happened for: 0 is the session's own agent, 1 and up a subagent running a job |
| `location` | where the thread's innermost frame was as it happened: the frame's id, its function, its instruction (`pc`), that instruction's span, from the runa-bin's source map, and `file`, the file the function is written in as the runa-bin's `sources` name it (`optimize/diagnose.runa` in a cookbook of many files; left out for source compiled from a string, and in logs from before programs had many files). Left out when nothing was running in the thread |
| `kind` | what happened; the other fields are the kind's, below |

A span is runa-bin's: lines and columns from 1, columns in characters, byte offsets from 0, in `file`. Every event that reports a line (`told`, `step_done`, `answered`, `sh`, `warned`, `printed`, `raised`, `paused`, `resumed`, …) reports it through `location`, so it names its file there.

Values are runa-bin's constants, tagged by `type` ([runa-bin's constants](https://github.com/rollrook-ai/runa-cc/blob/main/docs/runa-bin.md#constants-and-types)): `{"type": "str", "value": "2.4"}`, `{"type": "int", "value": 3}`, `{"type": "bool", "value": true}`, `{"type": "none"}`, `{"type": "list", "items": [...]}`, `{"type": "dict", "entries": [[key, value], …]}`, `{"type": "sh_result", "ok": true, "out": "…", "code": 0}`, `{"type": "job", "id": "j1"}`, `{"type": "window", "id", "app", "title"}`, `{"type": "failure", "failure": "ValueError", "message": "…"}`, and so on. A value is logged as a copy, whole, as it was when the event was written. A failure an event carries in its own right (`raised`, `defer_failed`, a frame's or a job's `failure`) is runa-eval's: `{"kind": "ValueError", "message": "…", "cause": null}`, `cause` another such failure for one raised `from` it.

## Inputs

`kind: "input"`, with `input` tagged by `type`:

| `type` | Fields | Comes from |
|---|---|---|
| `start` | `options`: `run_id`, `session_id`, `cookbook`, `project`, `mode` (`use`, `debug`), `harness`, `model`, `fork`, `stop_on_entry` (a run in debug mode stops before anything runs; absent, as in logs from before it, is false), `args` (the run's arguments: each parameter of the task `Start` names, mapped to its text as `runa-rt run start --args` or `RUNA_RT_ARGS` gave it, a JSON string as it is and any other JSON value as its JSON text; read by the parameter's annotation as the run starts, [hooks.md](hooks.md#run-arguments); absent when there are none), `prompt` (the run's prompt, given by `runa-rt run start --prompt`, `--prompt-file` or `RUNA_RT_PROMPT`; absent when none was, and the run takes the session's first prompt) | `runa-rt run start`, or `runa-rt fork` |
| `harness` | `harness`, `model` | a hook from a harness or model the run has not seen yet |
| `context` | `is_session_start`, `prompt` | `SessionStart` (`prompt` null) and `UserPromptSubmit` |
| `tool` | `tool_name`, `tool_input`, `agent_id` | `PostToolUse` |
| `turn_ended` | `tokens` (null unless the payload says) | `Stop` |
| `subagent_turn_ended` | `agent_id`, `job` (the job its transcript names, the first time), `last_message` | Claude Code's or Codex's `SubagentStop`, or the `Stop` of an Antigravity subagent's conversation |
| `answer` | `job`, `answer`: `value`, `why`, `by` (`agent`, `debugger`, `fork`). `value` is `true` or `false` for a yes-or-no question, an array of strings for a list, a string for text or a choice (checked against the choice's options as the turn ends), or `{"windows": [...]}` for a window or windows question, each pick `{"index": n}` (its number in the list asked among, from 1) or `{"app": "…", "title": "…"}`, and `{"windows": []}` for none | `runa-rt answer` |
| `debug` | `command`, tagged by `command`: `break` (`target`; a line's is `{"type": "line", "line", "file"}`, `file` the entry's when left out), `delete` (`id`), `clear` (`line`, and `file` when not the entry's), `step`, `next`, `finish`, `continue`, `pause`, `assign` (`name`, `value`: a Python literal as text, `"'2.4.1'"`, `"[1, 2]"`; `job`), `answer` (`value`, as JSON, `why`, `job`), `prompt` (`prompt`) | `runa-rt debug …` |
| `resume` | | going on from where a fork stopped its run |
| `tick` | `job` (left out for the session's own agent) | time has passed for a thread waiting on the clock between its agent's turns: a hook that waited out a sleep or a timer ([hooks.md](hooks.md#sleep-and-timers)), the prompt hook rook's wake sets off, or `runa-rt tick`; a wait the agent was handed to hold ends with it once its time has come |
| `hold` | `job` | a hook hands the agent the wait for the clock to hold, the time being further off than a hook waits |
| `stop` | | `runa-rt run stop` |
| `wake_missed` | `due_ms`, `tries` | `runa-rt wake-missed`: rook gave up waking the session's idle agent for a time come due ([hooks.md](hooks.md#waking-an-idle-agent)); written with a `warned` |

An input the run refuses (an answer of the wrong form, a debugger command in use mode, a `set` whose value is not a literal, …) is not written: it changed nothing. An answer to a choice that is none of its options is of the right form: it is written, and the question is asked again as the turn ends.

## Effects

| `kind` | Fields | Written when |
|---|---|---|
| `told` | `what` (`step`, `question`, `reminder`, `wait`, `spawn`, `rules`, `prompt`, `sleep`: to hold the turn while the program waits on the clock), `text` (as the program wrote it, shown as text; for `prompt`, the run's prompt), `prompt` (everything handed over) | the agent is handed something; `prompt` when it is told the run's prompt, which its program does not read, or that the cookbook leads from the prompt just submitted |
| `step_done` | `text` | the agent ends the turn it was handed a step for |
| `answered` | `question`, `form` (`yes`, `text`, `list`, `choice`, `window`, `windows`), `answer` | an answer is taken for the pending question |
| `unanswered` | `question` | a question goes unanswered past its third reminder, a choice answered with none of its options counting as unanswered; `raised` follows, with `Failure("the question on line N went unanswered")` |
| `sh` | `command`, `result`: `ok`, `out` (stdout then stderr, its last 20,000 characters), `code` (-1 for a timeout or a failure to start), `duration_ms` | `Sh` runs a command |
| `rollrook_called` | `call` (`notify`, `ask_user`, `list_events`, `list_mail`, `read_mail`), `args` (each parameter's value, a constant, by name; `title`, `body` and `question` as the text shown), `answer` (the constant the program got: `none` for `notify`, a `str` for `ask_user`, a `list` of `dict`s or a `dict` of `str` for the reads; left out when the call failed), `failure` (the message of the failure raised, left out when it answered) | RollRook answers a call of `rollrook`, or the call fails: no RollRook here, RollRook could not do it, or the user declined to answer ([hooks.md](hooks.md#rollrook)). An argument the call refuses before asking (a `TypeError`, a `ValueError`) writes none |
| `windows_found` | `query` (`app`, `window`, `stage`), `app` and `title` (left out when not given), `windows` (each `id`, `app`, `title`) | the window host answers `GetWindows`, `GetWindow` or `StageWindows`; where there is no host the query raises instead ([hooks.md](hooks.md#windows)) |
| `slot_written` | `frame`, `slot`, `name` (from the source map, `null` for a temporary), `value` (a constant), `by` (`program`, `call`, `debugger`) | an assignment (to an item of a list or dict too, written as the whole variable), an answer, `Sh`, a window query, a `for` item, a call's returned value, a job handle, a failure an `except` keeps, a method called on a variable (`items.append(x)`), the debugger's `set`. Only the variable written is logged: another that shares the same list or dict in the frame is not written again |
| `branch` | `holds`, `target` | a branch tests its condition |
| `loop_started` | `value` (what the loop walks, as it was when the walk began) | a `for` begins |
| `loop_round` | `round` (from 1; 0 when the loop is over), `item` (a `for` loop's item, a constant; `null` for a `while`) | a `for` or `while` head |
| `frame_pushed` | `frame`, `callee`, `name`, `caller` (`by`: `start`, `handler` with `handler`, `call` with `dest`, `job` with `job`), `args` (copies of the arguments, constants), `subject` | `Start`, a handler, a call, a job |
| `frame_ending` | `frame`, `how` (`ran_out`, `returned`, `failed`), `error` (the failure's message, else empty), `result`, `failure` (left out when it does not fail) | the body's end, `return`, a failure no try region of the frame catches |
| `frame_popped` | `frame`, `error`, `result`, `failure` | the frame's jobs and defers are done; a caller's call then keeps `result`, or raises `failure` |
| `defer_kept` | `frame`, `region`, `values` (each `slot` and `value`, a copy) | `Defer`, or a block `@Defer`, which captures nothing |
| `defer_run` | `frame`, `region`, `values` | a kept defer starts, its captured slots given back |
| `defer_failed` | `frame`, `region`, `failure` | a failure escapes a defer region; the frame's next defer runs |
| `warned` | `text` | `Warn`, or a `wake_missed` input |
| `printed` | `text` | `print`: the line goes to the log only, never to the agent or the user |
| `raised` | `failure` | a failure is raised at the instruction: by `raise` or `Fail`, by an expression (a `KeyError`, a `TypeError`, a limit), by a type check of a task's arguments or return value, by an unanswered question, by a window query with no host, by the step budget, or again at a call whose callee ended failed |
| `caught` | `target` | a try region of the frame catches the failure just raised; the run goes on at `target` |
| `runtime_error` | `message` | a fault in the runtime itself, which no `try` catches: a failure raised while a frame waits for its jobs or between its defers, a defer region the runa-bin does not have |
| `handler_queued` | `handler`, `event`, `subject` | an event matches a handler |
| `handler_declined` | `handler`, `frame` | a handler's `when=` does not hold |
| `job_spawned` | `job`, `task`, `name`, `is_in_turn` | `Async` |
| `job_attached` | `job`, `agent_id` | a subagent takes a job |
| `job_done` | `job`, `result`, `error`, `failure` | a job's frame is popped, or its subagent gave up on it (`the subagent stopped before its task ended`); a failed job does not fail the frame that started it |
| `job_result` | `job`, `result` (a `str`) | a job that returned nothing takes its subagent's last reply |
| `waiting` / `joined` | `jobs` | a thread starts waiting for jobs / they are done |
| `paused` | `reason` (`type`: `breakpoint` with `id`, `watch` with `id` and `name`, `step`, `next`, `finish`, `pause`, `fork`, `entry`) | the run stops |
| `resumed` | `by` | the run goes on from a stop |
| `breakpoint_set` / `breakpoint_cleared` | `breakpoint` / `id` | `break`, `watch` / `delete`, `clear` |
| `finished` | | nothing is left to run until a handler is set off again: the start task has ended and no timer is still to come due |
| `run_failed` | `error` | the run gives up, its status `failed`: the start task or a handler ended failed (`error` is the failure's message); or, between two yields, the program ran out of its step budget a fourth time (`Machine::MACHINE_BUDGET_REFILLS_MAX` is 3; each time the failure is raised, for a `try` to catch, with a full budget again), or ran more than 5,000,000 instructions (`Machine::MACHINE_INSTRUCTIONS_MAX`) ([hooks.md](hooks.md#the-step-budget)) |
| `timer_set` | `timer` (`t1`, `t2`, …), `task`, `name`, `args` (copies of the arguments, constants), `every_ms` (the interval, `null` for `After`), `due_ms` (when it first comes due, milliseconds since the Unix epoch) | `After` or `Every`; its `location` is the line that set it |
| `timer_fired` | `timer`, `name`, `due_ms` (when it was due), `next_ms` (when an `Every` comes due next; `null` once the timer runs no more), `line` and `file` (where the timer was set) | an input arrives at or after a timer's due time: its task is queued in the session's agent's thread, and runs as a handler does; `frame_pushed` follows with `caller` `{"by": "timer", "timer": "t1"}` when it starts |
| `timer_skipped` | as `timer_fired` | a timer comes due while its last firing is still queued or running: this one is dropped. An `Every` that missed several periods comes due once, and `next_ms` is the first period after the input's time |
| `timer_cancelled` | `timer`, `name`, `line`, `file` (where it was set) | `Cancel` of a timer still to come due, or whose firing is queued but not begun (that firing is dropped); a timer run out or cancelled before writes nothing |
| `sleeping` | `frame`, `until_ms` | `Sleep` begins; the thread waits on the clock, with no turn of its agent's |
| `woke` | `frame` | the first input at or after `until_ms` finds the thread between its agent's turns, and the sleep ends |
| `run_stopped` | | `stop`: the run runs nothing more, and its pending timers are cancelled |
| `prompt_set` | `prompt`, `by` (`first_prompt`, `debugger`, `none`) | the run takes the session's first prompt as its own, the debugger gives it one before it begins, or it begins with none and its prompt is empty; a prompt given at launch is the `start` input's |

## Replaying

`Replay` (`crates/runa-rt-core/src/replay.rs`) rebuilds a run:

1. The first event must be a `start` input; a run of the runa-bin is made from its options.
2. Each later input is applied in order, with its own `at_ms` as the time, and with every `Sh` given, in order, the result an `sh` event of the log recorded, so no command runs again. Every window query is given, in order, the windows a `windows_found` event recorded, and every call of `rollrook` the answer or the failure a `rollrook_called` event recorded, so RollRook is never asked and the user is never asked again.
3. Every event the replay writes is compared with the one the log holds; the first that differs is an error (`Diverged`), as is a command the log has no result for. A log only replays against the program it ran (the snapshot names its `source.hash`, and a changed program writes different events).

Time in a run is the time its inputs arrived: a timer comes due, and a sleep ends, at the first input whose `at_ms` is at or past its time, and every event that input causes carries that `at_ms`. A replay feeds each input with the `at_ms` the log recorded, so timers fire, are skipped and wake sleeps exactly as they did, whatever the clock says now; a fork goes on from its point at the time it is made.

`Replay::resume` does the same from a snapshot, feeding only the events past the snapshot's `seq`. `runa-rt replay --run R` rebuilds a run from its log alone and says whether it matches its snapshot. `Replay::rebuild_to(Some(n))` stops just after event `n`; the context at a point ([data-flow.md](data-flow.md)) is read that way.

## Writing

An input is applied under the run's lock (`runs/<run>/lock`, an exclusive `flock`), so concurrent hooks, such as Claude Code's asynchronous `PostToolUse`, take turns. Its events are appended to the log and synced, then the snapshot is replaced atomically. A crash between the two leaves the snapshot behind the log, and the next open replays the tail. A last line cut off as it was written is left out on reading: its input never finished, and the snapshot does not include it.

## Versioning

The log has no header: its version is that of the `start` input's reader. Within a version, kinds and fields are only ever added; a kind is never renamed or given another meaning. A change an old reader would misread is a new version of this page.

Timers added the inputs `tick`, `hold`, `stop` and `wake_missed`, the effects `timer_set`, `timer_fired`, `timer_skipped`, `timer_cancelled`, `sleeping`, `woke` and `run_stopped`, `told`'s `what: sleep` and the caller `timer`, within version 2.

Version 2 came with runa-bin 5, which replaces runa-bin 1 to 4 outright. Its values are typed constants where version 1 had `text`, `list`, `answer`, `command` and `job` values; `frame_ending`'s `how` lost `errored`; `loop_started` carries `value` in place of `items`; failures travel as `raised`, `caught`, `defer_failed` and the `failure` fields, and `runtime_error` is left to faults of the runtime. No reader reads both: a version 1 log belongs to a runa-bin this runtime no longer reads, so it is neither resumed nor replayed.
