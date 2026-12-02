# Data flow: context, fork and diff

Because a run is its event log, everything it knew and did at any point can be read back: what each frame's variables held, what the agent had been told, what it answered and why, what each command printed. From any point a run can be forked with a different judgement and carried on, and two runs can be laid side by side to see where they parted and what came of it. The types are in `crates/runa-rt-core/src/dataflow.rs`, `fork.rs` and `diff.rs`.

## Points

A point names a place in a run's history:

| Point | Command line | Is |
|---|---|---|
| an event | `--seq N` | just after event N |
| an instruction | `--at FUNCTION:PC` or `--at FUNCTION:PC#HIT` | just after the first (or HIT-th) event that happened at that instruction; FUNCTION is a function's id or its name (`release.check`) |
| the end | (neither) | after the last event |

"Just after event N" is the run's state once the instruction that wrote event N has finished: after an assignment's `slot_written` the slot holds its value and `pc` is past the assignment; after a `told` the thread waits on the agent. The run is rebuilt by replaying its log to there; no command runs again.

## Context

`runa-rt context --run R [--seq N | --at F:PC#HIT]`, or `DataFlow::context_at`, gives:

| Field | Holds |
|---|---|
| `seq`, `at_ms`, `location`, `line`, `file` | the point, when its input arrived, and where it happened: `file` is the line's file as the runa-bin's `sources` name it |
| `entry` | the program's entry file, as the runa-bin's `sources` name it; `runa-rt diff` names the first run's too |
| `status` | where the run stood |
| `threads` | for the session's agent and each subagent: every frame (function, line, `file`, `pc`, error, subject, ending) with its `variables` by name, the names the source map says can be read at its `pc`, each a typed constant (`{"type": "list", "items": [...]}`, [state.md](state.md#frames)); and what the thread waited on. A frame that called the one above it is at its call, and shows the call's line |
| `globals` | the program's globals, by name, each a constant the compiler computed; a module's other than the entry's as `module.name` (`optimize.diagnose.threshold`) |
| `harness`, `model` | the agent facts `agent.harness` and `agent.model` read |
| `told` | everything handed to the agent so far, in order: each step, question, reminder, wait, subagent start and the rules, with the program's text and the whole prompt |
| `answers` | each answer with its question, form, reason and who gave it (the agent, the debugger, a fork) |
| `commands` | each `Sh` with what it printed, its status and how long it ran |
| `warnings`, `errors` | `Warn` texts; the message of each frame that ended failed (`frame_ending` with `how: failed`), runtime errors, and why a run failed. `print` lines are not collected; they are the log's `printed` events |

Every record of `told`, `answers`, `commands`, `warnings` and `errors` carries its event's `seq`, `thread`, `line` and `file`.

The variables are read, not computed. To compute from them, `runa-rt debug print EXPR` and the debug protocol's `evaluate` take a Python expression and evaluate it with runa-eval against a copy of a frame of the run as it stands ([debugger.md](debugger.md#variables-and-expressions)); for an earlier point, fork a copy there (`runa-rt fork --run R --seq N`) and ask the copy.

## Fork

`runa-rt fork --run R --seq N (--answer JSON [--why W] | --set NAME=VALUE [--job J]) [--session S] [--run-id ID]`, or `DataFlow::fork`, makes a new run of the same program that is where the parent was at the point, changes one thing, and goes on.

* **Another answer.** Event N must be an `answer` input, or a debugger `answer`; `--answer` is JSON, as the debugger's `answer` takes it (`true`, `["a"]`, `"text"` for text or a choice, a window's number, `null`). The fork is fed every input of the parent before it, then given the new answer in its place, with `by: fork` and the reason given. Like the parent there, it then waits for the agent to end its turn, and from then on goes its own way: the next step it hands is the one the new answer leads to. A debugger answer given at a stop before the question was put to the agent (see [debugger.md](debugger.md)) has no turn to wait for: the fork, stopped there as the parent was, takes the new answer and goes on as `continue` would, handing back its next step (or stopping at the next breakpoint the parent had set).
* **Another variable.** The fork is fed the parent's inputs up to the one during which event N was written, and stops just after N (`paused`, reason `fork`), mid-turn if that is where N is. The variable is set in the innermost frame of the thread (the session's agent's, or the job's with `--job`), as the debugger's `set` does, VALUE a Python literal (`--set 'version="2.4.1"'`, `--set count=3`, `--set 'files=["a"]'`), and the run is moved on as `continue` would move it, handing back its next step (`instruction`).
* **Nothing.** As for a variable, with no change: a copy of the run up to N.

While being fed, the fork's commands get the results the parent's log recorded; once it goes its own way, commands run for real. The fork's own log is complete on its own: its `start` input carries `fork` (`parent_run`, `parent_seq`, `pause_at`, `change`), its run id and its session; then come the copied inputs and the change. Replaying it gives the fork back, like any run. A fork given `--session` becomes the run that session's hooks drive; without one it is driven with `--run`, and its questions name the run (`runa-rt answer --run ID …`).

Because the fork's events carry the same numbers as the parent's up to the point, `context` and `diff` line the two up event by event.

## Diff

`runa-rt diff RUN_A RUN_B`, or `RunDiff::between`, compares two runs' data flow. Events are compared by what they record and where (thread, frame, function, instruction), not by their numbers or times; the `start` inputs are not compared, since a fork's names its parent, and `told` events are compared by kind and the program's text, not by the prompts around it, which name each run's own session.

| Field | Holds |
|---|---|
| `common_events` | how many events the runs share before they part |
| `divergence` | the first event that differs, on each side (`null` on a side whose log ended there); `null` when neither differs |
| `told`, `answers`, `commands` | each side's records from the point they parted on |
| `variables` | each variable that ends up different, by thread, frame depth and function: its value on each side, a constant, `null` where it is not set |
| `status` | where each run stands |
| `time_ms` | how long each ran after they parted, from the first differing event to its last |
| `total_ms` | each run's whole span; a fork's includes its parent's time up to the fork |
| `tokens` | the tokens each run's turns used, summed, when the harness reported them; `null` otherwise. read from the session's transcript at each `Stop` ([hooks.md](hooks.md#tokens)) |

## The agent's context and memory

`runa-rt agent-context (--run R | --session S) [--seq N | --at F:PC#HIT] [--job J] [--limit N]`, the debug protocol's `agentContext` request, or `DataFlow::agent_context`, gives what the agent itself worked from at a point: its conversation as its harness's transcript had it then, and the memory files and skills its harness loads for the project. The types are in `crates/runa-rt-core/src/agent.rs`, `transcript.rs` and `memory.rs`. The transcript, the working directory and the config folder come from the record the hooks keep ([hooks.md](hooks.md#the-agents-record)); a job's subagent is found through the job's `agent_id`, and a job run in its agent's own turn (Codex) reads the session's transcript. To ask the agent rather than read it, `agentAsk` asks a copy of it ([debugger.md](debugger.md#asking-a-copy-of-the-agent)).

| Field | Holds |
|---|---|
| `harness`, `model` | the harness; the model of the agent's last model call before the point, else the one the hooks named |
| `seq`, `atMs` | the event the point is just after and its time; transcript lines with a later timestamp are left out, so a past point shows the conversation as it was then. At the end nothing is left out |
| `transcript` | the transcript read |
| `contextTokens` | what the window held at the last model call before the point: for Claude Code the last assistant message's `input_tokens`, `cache_creation_input_tokens`, `cache_read_input_tokens` and `output_tokens`; for Codex the last `token_count` event's `last_token_usage` `input_tokens` (which counts the cached ones) and `output_tokens`; for Antigravity the last model call's `input_tokens`, `cache_read_tokens` and `output_tokens`; `null` when none says |
| `entries` | the latest entries, oldest first: `index` in the whole conversation, `atMs`, `role`, `text`, `tool`, `isTruncated`, `fromProgram`, `isCompactedAway` |
| `omitted` | how many entries before them are left out |
| `memory` | each memory file the harness loads for the working directory, as it reads now: `scope`, `path`, `text`, `bytes`, `isTruncated`, and `changedAfter` when it was changed after the point (never at the end) |
| `skills` | each skill installed: `name`, `path` and its front matter's `description` |
| `problem` | why the conversation could not be read, in one sentence: no record yet, a transcript gone, a job no subagent has taken; `null` when it was. The rest still comes back, the memory from the run's `project` when there is no record |

An entry's `role` is one of these:

| Role | Claude Code | Codex | Antigravity |
|---|---|---|---|
| `user` | a user message's text, a queued prompt | a user message, but Codex's own context (`<environment_context>`, AGENTS.md instructions) | a `USER_INPUT` step's words, inside its `<USER_REQUEST>` |
| `assistant` | a text block | an assistant message | a `PLANNER_RESPONSE` step's `content` |
| `thinking` | a thinking block (`[redacted]` when redacted) | a reasoning item's summary | a `PLANNER_RESPONSE` step's `thinking` |
| `toolCall` | a `tool_use` block | a `function_call`, `custom_tool_call`, `local_shell_call` or `web_search_call` | each of a `PLANNER_RESPONSE` step's `tool_calls` |
| `toolResult` | a `tool_result` block | a call's output | any other step of the model's (`RUN_COMMAND`, `GENERIC`, …): its `content`, else its `error` |
| `system` | a meta user message (a Stop hook's feedback among them), a hook's added context, a system line with content, the mark of a compaction (`compact_boundary`) | a developer message, Codex's own context | a `SYSTEM_MESSAGE` step: a hook's added context or a Stop hook's reason |
| `summary` | a compaction's summary (`isCompactSummary`), a `summary` line | a `compacted` line | a `CHECKPOINT` step |

`tool` names the tool of a call and of its result. A call's `text` is its input in short: its `command` (or `cmd`, a `bash -lc` wrapper taken off) for a shell, its `file_path` (or `notebook_path`, `path`) for an edit or a read, else its input as compact JSON. `fromProgram` marks a `user` or `system` entry that holds a prompt runa-rt handed the agent, or the program's text of one: a `told` event's `prompt` or `text`. `isCompactedAway` marks the entries before the last compaction before the point, no longer in the window as themselves.

The body stays under 200,000 characters, as roost relays at most 256 Ki: each entry's text is cut to 4,000 characters and each memory file's to 16,000, the memory files together to 96,000, the skills' descriptions to 300 and at most 200 skills are given; then entries are taken newest first while they fit, at most `limit` (200 by default, 1000 at most). `isTruncated` marks a cut text.

The memory files, in the order the harness loads them:

| Harness | Scope | Files |
|---|---|---|
| Claude Code | `user` | `<config>/CLAUDE.md` |
| | `project` | `CLAUDE.md` and `.claude/CLAUDE.md` in each directory from the filesystem's root down to the working directory |
| | `local` | `CLAUDE.local.md` likewise |
| | `rules` | `.claude/rules/*.md` in the working directory |
| | `auto` | `<config>/projects/<the working directory, each character but a letter or digit made ->/memory/*.md`, `MEMORY.md` first |
| Codex | `user` | `<config>/AGENTS.override.md`, else `<config>/AGENTS.md` |
| | `project` | `AGENTS.override.md`, else `AGENTS.md`, in each directory from the git root (else the working directory) down to the working directory |
| Antigravity | `user` | `GEMINI.md`, then `AGENTS.md`, in `~/.gemini/config` |
| | `project` | `GEMINI.md`, then `AGENTS.md`, in each directory from the git root (else the working directory) down to the working directory |

Skills are `.claude/skills/*/SKILL.md` in the working directory and `<config>/skills/*/SKILL.md` for Claude Code; `.agents/skills/*/SKILL.md` in each directory from the git root down to the working directory, and `<config>/skills/*/SKILL.md` for Codex or `~/.gemini/config/skills/*/SKILL.md` for Antigravity.

In the debug protocol each frame's scopes also hold `Agent`, after `Run`: `model`; `context` (`N entries · T tokens`), whose parts are its entries, `[index] role` with its text, newest last; and `memory` (`N files`), whose parts are the files by path with their text. It is read at the end, for the agent of the frame's thread, and marked `expensive`, since it reads the transcript.

## For the site

The same material, for readers of the Runa docs: a run keeps a trace from which `runa-gdb` (and the app) can show the context at any step: the variables, every step the agent was told, every judgement with its reason and every command's output; and a run can be forked at a judgement, answered the other way, and compared with the original, to see what that judgement decided.
