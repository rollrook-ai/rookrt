# Run state, version 2

`runs/<run>/state.json` is a snapshot of a run after the input it last applied: what replaying its event log ([event-log.md](event-log.md)) against its runa-bin gives back, kept so a hook does not replay the whole log each time. It is never ahead of the log; when it is behind, or missing, opening the run replays what it lacks. The Rust type is `RunState` in `crates/runa-rt-core/src/state.rs`, which this page describes. It is the shape runa-bin's "What runtime state refers to" sketches, with threads for subagents.

```json
{
  "format": "runa-rt-state",
  "version": 2,
  "run_id": "demo",
  "session_id": "s1",
  "cookbook": "release",
  "project": "/src/app",
  "program_hash": "sha256:c4eb…",
  "mode": "use",
  "harness": "claude",
  "model": null,
  "status": { "status": "waiting" },
  "seq": 8,
  "threads": [
    {
      "id": 0, "job": null,
      "stack": [
        { "id": 1, "function": 0, "pc": 1,
          "slots": [ { "type": "str", "value": "2.4" }, { "type": "list", "object": 0 }, null ],
          "heap": { "objects": [ { "kind": "list", "items": [ { "type": "str", "value": "a.py" } ] } ] },
          "error": "", "result": null, "defers": [], "jobs": [],
          "ending": null, "subject": "", "caller": { "by": "start" } }
      ],
      "pending": { "kind": "ask", "form": "yes", "question": "Do the tests pass?", "line": 3,
                   "answer": { "value": true, "why": "all green", "by": "agent" } },
      "reminders": 0, "notices": [], "queue": [], "warnings": []
    }
  ],
  "jobs": {},
  "job_count": 0,
  "frame_count": 1,
  "is_ruled": false,
  "is_idle_fired": false,
  "prompt": "Ship version 2.4.",
  "prompt_by": "launch",
  "is_prompt_told": false,
  "is_begun": true,
  "debug": { "breakpoints": [], "breakpoint_count": 0, "step": null, "skip": null,
             "paused": null, "pause_request": null }
}
```

## The run

| Field | Is |
|---|---|
| `format`, `version` | `runa-rt-state` and 2; a snapshot of another format or version is ignored and the log replayed |
| `run_id`, `session_id` | the run, and the session whose hooks drive it (`null` for a fork not yet given one) |
| `cookbook` | the name the agent is told the steps come from |
| `project` | where `Sh` runs, and what edited paths are made relative to |
| `program_hash` | the `hash` of the runa-bin's one source, or of each of its `sources` in order, joined by `+`; a state is never resumed against another program |
| `mode` | `use`, or `debug`: only a run in debug mode stops at breakpoints or takes debugger changes |
| `harness`, `model` | what the hooks said; `agent.harness` and `agent.model` read them, and `Async` runs a job in turn on any harness but `claude`, `codex` and `agy` |
| `status` | `running`, `waiting` (on the session's own agent), `sleeping` with `until_ms` (on the clock, with nothing for the agent until then: a task of the session's agent sleeps, or the start task has returned and a timer has not come due), `paused` (by the debugger or a fork), `done` (nothing left until a handler fires, and no timer to come due), `stopped` (by `runa-rt run stop`; it takes inputs but runs nothing), or `failed` with `error`: the start task or a handler ended with a failure no `try` caught, or the run went past what it may compute without a step ([event-log.md](event-log.md#effects)); a failed run takes inputs but runs nothing |
| `seq` | the last event written; the log past it is what a resume replays |
| `jobs` | each job by id (`j1`, `j2`, …): `function`, `name`, `status` (`starting`, `running`, `in_turn`, `done`), `agent_id`, `thread`, `result` (what its task returned, a constant, or the subagent's last reply as a `str` when it returned nothing), `error` (the message of the failure it ended with, else empty) and `failure` (that failure, left out when it did not fail), which reading `job.result` raises |
| `timers` | each timer `After` or `Every` set, by id (`t1`, `t2`, …): `function`, `name`, `args` (constants copied as it was set), `every_ms` (`null` for `After`), `due_ms` (when it next comes due), `status` (`pending`, `done` once an `After` has come due, `cancelled`), `firings` (how many times its task has been queued), `is_firing` (a firing is queued or running, so the next one due is skipped), `line` and `file` (where it was set). Left out when there are none |
| `job_count`, `timer_count`, `frame_count` | counters for the next job, timer and frame ids |
| `is_ruled` | whether the rules have been told this session |
| `is_idle_fired` | whether `@OnIdle` handlers have fired since the last prompt |
| `prompt` | the run's prompt, the words it started from, which the program reads as `prompt`; `null` while the run waits for the session's first prompt to take as its own ([hooks.md](hooks.md#the-runs-prompt)) |
| `prompt_by` | where the prompt came from: `launch` (`--prompt`, `--prompt-file` or `RUNA_RT_PROMPT`), `first_prompt` (the session's first prompt), `debugger` (set before the run began), `none` (none came before the run began, so it is empty); `null` while it waits |
| `is_prompt_told` | whether the agent has the prompt: told it, or given it as its own first message |
| `is_begun` | whether the run has run an instruction; from then its prompt is fixed |

## Threads

A thread is one agent running the program. Thread 0 is the session's own agent; `Async` on Claude Code, Codex or Antigravity adds a thread for the subagent that runs the job, and the job's frame is pushed there ([hooks.md](hooks.md#jobs-in-subagents)). A job run in turn (a harness runa-rt does not know, or a subagent's own `Async`) is a frame on the spawning thread.

| Field | Is |
|---|---|
| `job` | the job a subagent's thread runs |
| `stack` | the frames, the innermost last |
| `pending` | what the thread waits on from its agent: `sleep` (`until_ms`, `line`: the agent holds its turn while the thread waits on the clock further off than a hook waits, [hooks.md](hooks.md#sleep-and-timers)), `step` (`text`, `line`, `job` for the step that starts a subagent, and `windows`, the windows its `on=` gives computer use on), `ask` (`form`: `yes`, `text`, `list`, `choice`, `window` or `windows`; `question`, `line`, `answer` once given, `options` for a choice, `among` for a window question asked among a list, `windows` as for a step, and `rejected`, the last answer of a choice that was none of its options), or `wait` (`jobs`, `line`); each with `file`, the file of `line` as the runa-bin's `sources` name it. `windows`, `options`, `among` and `rejected` are left out when empty; a window is `{"id", "app", "title"}` |
| `reminders` | how many turns ended with the question unanswered, or answered with none of a choice's options |
| `notices` | rule changes to tell the agent with its next step |
| `queue` | handlers due (`handler`, `subject`), run before the next instruction |
| `timers_due` | in the session's agent's thread, the ids of the timers come due whose tasks have not begun, run after the handlers due and, like them, one at a time; left out when empty |
| `warnings` | `Warn` texts not yet shown to the user |

## Frames

| Field | Is |
|---|---|
| `id` | unique in the run; events name frames by it |
| `function`, `pc` | the function and the next instruction, or, while the thread yields, the instruction it yields at |
| `slots` | the frame's slots, `null` until written, each a value as runa-eval holds it, tagged by `type`: `none`, `bool`, `int`, `float`, `str` (`value`); `tuple` (`items`); `range` (`start`, `stop`, `step`); `sh_result` (`ok`, `out`, `code`); `job` (`id`); `timer` (`id`); `window` (`id`, `app`, `title`); `skill` (`name`, `path`); `failure` (`failure`: `kind`, `message`, `cause`); `list` and `dict` (`object`, the index of the list or dict in `heap`); and a `for` loop's `cursor` (`source`, `next`), which the program never reads |
| `heap` | the lists and dicts the frame's values hold, `{"objects": [...]}`: each `{"kind": "list", "items"}` or `{"kind": "dict", "dict": [[key, value], …]}`, in insertion order. Within a frame, two slots holding the same object share it, as Python shares a list; a value that leaves the frame is a copy (below) |
| `error` | empty while it runs; while it ends, the message of the failure it ends with, else empty |
| `result` | what `return` gave, a constant; `null` for none |
| `failure` | the failure it ends with, `{"kind", "message", "cause"}` (`kind` one of `Failure`, `ValueError`, `TypeError`, `KeyError`, `IndexError`, `ZeroDivisionError`), which its caller raises again at its call; left out when it does not fail |
| `defers` | the kept defers, last kept last: `region` and the captured `values` (`slot`, `value`, a constant; `null` for a slot not written). An inline `Defer(f, …)` captures its arguments; a block `@Defer` captures nothing and reads the frame's slots as they are when it runs |
| `jobs` | the jobs it started, waited for before its defers run |
| `sleep_until_ms` | while the frame sleeps at a `sleep`, when it wakes; left out otherwise. A sleeping frame's `pc` stays at the `sleep`, and handlers and timers due run above it meanwhile |
| `ending` | `null`, or `how` (`ran_out`, `returned`, `failed`) and `stage`: `jobs` (waiting for them), `defers` (about to run the next, or pop), `in_defer` (with `region`) |
| `subject` | what set a handler off |
| `caller` | `start`, `handler` (`handler`), `call` (`dest`: where the caller keeps the value), `job` (`job`), or `timer` (`timer`: a timer's task, run as a handler is) |

A frame's `pc` stays at its call while a task it called runs, so a backtrace shows the line of the call, and a failure the callee ends with is raised there.

Values outside a frame are runa-bin's **constants**, tagged by `type` as runa-bin's [Constants and types](https://github.com/rollrook-ai/runa-cc/blob/main/docs/runa-bin.md#constants-and-types) describes: `{"type": "str", "value": "x"}`, `{"type": "int", "value": 3}`, `{"type": "list", "items": [...]}`, `{"type": "dict", "entries": [[key, value], …]}`, `{"type": "sh_result", "ok", "out", "code"}`, `{"type": "job", "id": "j1"}`, `{"type": "failure", "failure": "ValueError", "message": "…"}`, and so on. A value that crosses frames is copied as a constant: a call's or a job's arguments, what `return` gives, a job's result, an inline defer's captured arguments. A list passed to a task and changed there is not changed in the caller.

## The debugger's part

`debug.breakpoints` holds each breakpoint (`id`, `target`, a line's with the `file` it is in named in full, `places` for a line's statement entries, `hits`); `step` the stepping in hand (`step`, `next` and `finish` with `thread` and `depth`, `pause`); `skip` the point a resumed run does not stop at again before it runs something; `paused` where it stopped (`thread`, `frame`, `function`, `pc`, `line`, `file`, `reason`; at `entry` no frame has run, so `frame`, `function` and `pc` are null and `line` 0); `pause_request` a watch's stop, taken before the next instruction. See [debugger.md](debugger.md).

## Compatibility

Fields are only added. A snapshot that does not read as this version (an older one missing a field, or another `format` or `version`) is ignored, and the run is rebuilt from its log. A snapshot is a cache: deleting it loses nothing. Version 2 came with runa-bin 5, whose values are typed: version 1 snapshots, and the logs and programs of the runs they belong to, are of runa-bin 1 to 4, which this runtime no longer reads.
