# The event log, version 1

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

A span is runa-bin's: lines and columns from 1, columns in characters, byte offsets from 0, in `file`. Every event that reports a line (`told`, `step_done`, `answered`, `sh`, `warned`, `runtime_error`, `paused`, `resumed`, …) reports it through `location`, so it names its file there.

## Inputs

`kind: "input"`, with `input` tagged by `type`:

| `type` | Fields | Comes from |
|---|---|---|
| `start` | `options`: `run_id`, `session_id`, `cookbook`, `project`, `mode` (`use`, `debug`), `harness`, `model`, `fork`, `stop_on_entry` (a run in debug mode stops before anything runs; absent, as in logs from before it, is false), `args` (the run's arguments: each parameter of the task `start` names, mapped to a string, an array of strings or a boolean, given by `runa-rt run start --args` or `RUNA_RT_ARGS`; absent when there are none), `prompt` (the run's prompt, given by `runa-rt run start --prompt`, `--prompt-file` or `RUNA_RT_PROMPT`; absent when none was, and the run takes the session's first prompt) | `runa-rt run start`, or `runa-rt fork` |
| `harness` | `harness`, `model` | a hook from a harness or model the run has not seen yet |
| `context` | `is_session_start`, `prompt` | `SessionStart` (`prompt` null) and `UserPromptSubmit` |
| `tool` | `tool_name`, `tool_input`, `agent_id` | `PostToolUse` |
| `turn_ended` | `tokens` (null unless the payload says) | `Stop` |
| `subagent_turn_ended` | `agent_id`, `job` (the job its transcript names, the first time), `last_message` | Claude Code's `SubagentStop` |
| `answer` | `job`, `answer`: `value` (`true`/`false`, a list of text, or text), `why`, `by` (`agent`, `debugger`, `fork`) | `runa-rt answer` |
| `debug` | `command`, tagged by `command`: `break` (`target`; a line's is `{"type": "line", "line", "file"}`, `file` the entry's when left out), `delete` (`id`), `clear` (`line`, and `file` when not the entry's), `step`, `next`, `finish`, `continue`, `pause`, `assign` (`name`, `value`, `job`), `answer` (`value`, `why`, `job`), `prompt` (`prompt`) | `runa-rt debug …` |
| `resume` | | going on from where a fork stopped its run |

An input the run refuses (an answer of the wrong form, a debugger command in use mode, …) is not written: it changed nothing.

## Effects

| `kind` | Fields | Written when |
|---|---|---|
| `told` | `what` (`step`, `question`, `reminder`, `wait`, `spawn`, `rules`, `prompt`), `text` (as the program wrote it; for `prompt`, the run's prompt), `prompt` (everything handed over) | the agent is handed something; `prompt` when it is told the run's prompt, which its program does not read, or that the cookbook leads from the prompt just submitted |
| `step_done` | `text` | the agent ends the turn it was handed a step for |
| `answered` | `question`, `form`, `answer` | an answer is taken for the pending question |
| `unanswered` | `question` | a question goes unanswered past its third reminder |
| `sh` | `command`, `result`: `ok`, `out` (stdout then stderr, its last 20,000 characters), `code` (-1 for a timeout or a failure to start), `duration_ms` | a command runs |
| `slot_written` | `frame`, `slot`, `name` (from the source map, `null` for a temporary), `value`, `by` (`program`, `call`, `debugger`) | `let`, `ask`, `sh`, a `for` item, a `call`'s returned value, a job handle, `set` |
| `branch` | `holds`, `target` | a branch tests its condition |
| `loop_started` | `items` | a `for` begins |
| `loop_round` | `round` (from 1; 0 when the loop is over), `item` | a `for` or `while` head |
| `frame_pushed` | `frame`, `callee`, `name`, `caller` (`by`: `start`, `handler` with `handler`, `call` with `dest`, `job` with `job`), `args`, `subject` | `start`, a handler, `call`, a job |
| `frame_ending` | `frame`, `how` (`ran_out`, `returned`, `failed`, `errored`), `error`, `result` | `end`, `return`, `fail`, a runtime error |
| `frame_popped` | `frame`, `error`, `result` | the frame's jobs and defers are done |
| `defer_kept` | `frame`, `region`, `values` (each `slot` and `value`) | `defer` |
| `defer_run` | `frame`, `region`, `values` | a kept defer starts, its captured slots given back |
| `warned` | `text` | `warn` |
| `runtime_error` | `message` | an instruction cannot run: a slot not set, `for` over what is not a list, an unanswered question, … |
| `handler_queued` | `handler`, `event`, `subject` | an event matches a handler |
| `handler_declined` | `handler`, `frame` | a handler's `if` does not hold |
| `job_spawned` | `job`, `task`, `name`, `is_in_turn` | `spawn` |
| `job_attached` | `job`, `agent_id` | a subagent takes a job |
| `job_done` | `job`, `result`, `error` | a job's frame is popped, or its subagent gave up on it |
| `job_result` | `job`, `result` | a job that returned nothing takes its subagent's last reply |
| `waiting` / `joined` | `jobs` | a thread starts waiting for jobs / they are done |
| `paused` | `reason` (`type`: `breakpoint` with `id`, `watch` with `id` and `name`, `step`, `next`, `finish`, `pause`, `fork`, `entry`) | the run stops |
| `resumed` | `by` | the run goes on from a stop |
| `breakpoint_set` / `breakpoint_cleared` | `breakpoint` / `id` | `break`, `watch` / `delete`, `clear` |
| `finished` | | nothing is left to run until a handler is set off again |
| `run_failed` | `error` | more than 1,000 instructions ran without a yield |
| `prompt_set` | `prompt`, `by` (`first_prompt`, `debugger`, `none`) | the run takes the session's first prompt as its own, the debugger gives it one before it begins, or it begins with none and its prompt is empty; a prompt given at launch is the `start` input's |

## Replaying

`Replay` (`crates/runa-rt-core/src/replay.rs`) rebuilds a run:

1. The first event must be a `start` input; a run of the runa-bin is made from its options.
2. Each later input is applied in order, with its own `at_ms` as the time, and with every `sh` given, in order, the result an `sh` event of the log recorded, so no command runs again.
3. Every event the replay writes is compared with the one the log holds; the first that differs is an error (`Diverged`), as is a command the log has no result for. A log only replays against the program it ran (the snapshot names its `source.hash`, and a changed program writes different events).

`Replay::resume` does the same from a snapshot, feeding only the events past the snapshot's `seq`. `runa-rt replay --run R` rebuilds a run from its log alone and says whether it matches its snapshot. `Replay::rebuild_to(Some(n))` stops just after event `n`; the context at a point ([data-flow.md](data-flow.md)) is read that way.

## Writing

An input is applied under the run's lock (`runs/<run>/lock`, an exclusive `flock`), so concurrent hooks, such as Claude Code's asynchronous `PostToolUse`, take turns. Its events are appended to the log and synced, then the snapshot is replaced atomically. A crash between the two leaves the snapshot behind the log, and the next open replays the tail. A last line cut off as it was written is left out on reading: its input never finished, and the snapshot does not include it.

## Versioning

The log has no header: its version is that of the `start` input's reader. Kinds and fields are only ever added; a kind is never renamed or given another meaning. A change an old reader would misread is a new version of this page, with the runtime reading both.
