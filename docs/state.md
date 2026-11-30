# Run state, version 1

`runs/<run>/state.json` is a snapshot of a run after the input it last applied: what replaying its event log ([event-log.md](event-log.md)) against its runa-bin gives back, kept so a hook does not replay the whole log each time. It is never ahead of the log; when it is behind, or missing, opening the run replays what it lacks. The Rust type is `RunState` in `crates/runa-rt-core/src/state.rs`, which this page describes. It is the shape runa-bin's "What runtime state refers to" sketches, with threads for subagents.

```json
{
  "format": "runa-rt-state",
  "version": 1,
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
          "slots": [ { "kind": "text", "text": "2.4" }, null ],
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
| `format`, `version` | `runa-rt-state` and 1; a snapshot of another format or version is ignored and the log replayed |
| `run_id`, `session_id` | the run, and the session whose hooks drive it (`null` for a fork not yet given one) |
| `cookbook` | the name the agent is told the steps come from |
| `project` | where `sh` runs, and what edited paths are made relative to |
| `program_hash` | the `hash` of the runa-bin's one source, or of each of its `sources` in order, joined by `+`; a state is never resumed against another program |
| `mode` | `use`, or `debug`: only a run in debug mode stops at breakpoints or takes debugger changes |
| `harness`, `model` | what the hooks said; `agent.harness` and `agent.model` read them, and `spawn` runs a job in turn on any harness but `claude` |
| `status` | `running`, `waiting` (on the session's own agent), `paused` (by the debugger or a fork), `done` (nothing left until a handler fires), or `failed` with `error`; a failed run takes inputs but runs nothing |
| `seq` | the last event written; the log past it is what a resume replays |
| `jobs` | each job by id (`j1`, `j2`, …): `function`, `name`, `status` (`starting`, `running`, `in_turn`, `done`), `agent_id`, `thread`, `result`, `error` |
| `job_count`, `frame_count` | counters for the next job and frame ids |
| `is_ruled` | whether the rules have been told this session |
| `is_idle_fired` | whether `on idle` has fired since the last prompt |
| `prompt` | the run's prompt, the words it started from, which the program reads as `prompt`; `null` while the run waits for the session's first prompt to take as its own ([hooks.md](hooks.md#the-runs-prompt)) |
| `prompt_by` | where the prompt came from: `launch` (`--prompt`, `--prompt-file` or `RUNA_RT_PROMPT`), `first_prompt` (the session's first prompt), `debugger` (set before the run began), `none` (none came before the run began, so it is empty); `null` while it waits |
| `is_prompt_told` | whether the agent has the prompt: told it, or given it as its own first message |
| `is_begun` | whether the run has run an instruction; from then its prompt is fixed |

## Threads

A thread is one agent running the program. Thread 0 is the session's own agent; `spawn` on Claude Code adds a thread for the subagent that runs the job, and the job's frame is pushed there. A job run in turn (Codex, or a subagent's own `spawn`) is a frame on the spawning thread.

| Field | Is |
|---|---|
| `job` | the job a subagent's thread runs |
| `stack` | the frames, the innermost last |
| `pending` | what the thread waits on from its agent: `step` (`text`, `line`, and `job` for the step that starts a subagent), `ask` (`form`, `question`, `line`, `answer` once given), or `wait` (`jobs`, `line`); each with `file`, the file of `line` as the runa-bin's `sources` name it |
| `reminders` | how many turns ended with the question unanswered |
| `notices` | rule changes to tell the agent with its next step |
| `queue` | handlers due (`handler`, `subject`), run before the next instruction |
| `warnings` | `warn` texts not yet shown to the user |

## Frames

| Field | Is |
|---|---|
| `id` | unique in the run; events name frames by it |
| `function`, `pc` | the function and the next instruction, or, while the thread yields, the instruction it yields at |
| `slots` | the frame's slots, `null` until written. A value is tagged by `kind`: `text` (`text`), `list` (`items`), `answer` (`yes`), `command` (`ok`, `out`, `code`), `job` (`job`), and a loop's own `cursor` (`items`, `next`) and `counter` (`count`) |
| `error` | empty until a task it ran fails; while it ends, why |
| `result` | what `return` gave |
| `defers` | the kept defers, last kept last: `region` and the captured `values` (`slot`, `value`) |
| `jobs` | the jobs it started, waited for before its defers run |
| `ending` | `null`, or `how` (`ran_out`, `returned`, `failed`, `errored`) and `stage`: `jobs` (waiting for them), `defers` (about to run the next, or pop), `in_defer` (with `region`) |
| `subject` | what set a handler off |
| `caller` | `start`, `handler` (`handler`), `call` (`dest`: where the caller keeps the value), or `job` (`job`) |

## The debugger's part

`debug.breakpoints` holds each breakpoint (`id`, `target`, a line's with the `file` it is in named in full, `places` for a line's statement entries, `hits`); `step` the stepping in hand (`step`, `next` and `finish` with `thread` and `depth`, `pause`); `skip` the point a resumed run does not stop at again before it runs something; `paused` where it stopped (`thread`, `frame`, `function`, `pc`, `line`, `file`, `reason`; at `entry` no frame has run, so `frame`, `function` and `pc` are null and `line` 0); `pause_request` a watch's stop, taken before the next instruction. See [debugger.md](debugger.md).

## Compatibility

Fields are only added. A snapshot that does not read as this version (an older one missing a field, or another `format` or `version`) is ignored, and the run is rebuilt from its log. A snapshot is a cache: deleting it loses nothing.
