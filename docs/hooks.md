# Hooks

`runa-rt hook <claude|codex> [EVENT]` takes one hook payload on stdin, moves the run its session drives (`session_id` in the payload, mapped to a run by `runa-rt run start --session`), and prints what the harness expects, or nothing. A hook never fails the agent: it always exits 0, prints nothing when the session drives no run or the payload is not a JSON object, and writes any failure to `runa-rt.log` in the state directory. EVENT defaults to the payload's `hook_event_name`.

A run of a program whose start task takes parameters is launched with their values: `runa-rt run start --args '{"version": "2.4", "files": ["a", "b"], "signed": true}'`, else the same JSON in `RUNA_RT_ARGS`. A string is text, an array of strings a list, `true` or `false` a yes or no answer. A parameter with no value, a name the task does not take or a value of another kind refuses the start (`task release takes version; give it a value`) and no run is made. `runa-rt run params --program F` prints the start task and its parameters (`{"task": "release", "params": ["version"]}`, `null` and `[]` for a program that starts none), for whoever asks for the values.

Before the event's own input, a hook whose harness, or whose payload's `model`, differs from what the run knows writes a `harness` input, which `agent.harness`, `agent.model` and `spawn` read.

## The run's prompt

Every run has a prompt, the words it starts from, which its program reads as `prompt` ([runa-cc's language notes](https://github.com/rollrook-ai/runa-cc/blob/main/docs/language-notes.md)). It is given at launch with `runa-rt run start --prompt "<text>"`, or `--prompt-file <path>` for a long one (`-` reads standard input), else taken from `RUNA_RT_PROMPT`, which rook-link sets for a session it starts from a spawn ([rook's runa.md](../host/docs/runa.md#running-a-program)). A run launched with none takes the first prompt the session's user submits before the run has begun (`UserPromptSubmit`), and writes `prompt_set` (`by: first_prompt`); one that begins running before any prompt arrives, as at a Stop with no prompt before it, has an empty prompt (`by: none`). Under the debugger, a run stopped at entry has not begun, and `runa-rt debug prompt "<text>"` or the protocol's `setPrompt` gives it one ([debugger.md](debugger.md)). Once the run has begun its prompt is fixed: later prompts are only prompts, which `on prompt` handlers read as `subject`. `start` inputs are unchanged: `--args` and `RUNA_RT_ARGS` give the start task's parameters, and the prompt is apart from them. The state keeps it as `prompt` and `prompt_by` ([state.md](state.md)), `runa-rt status` shows it, and `status --json` and the debugger's `inspect` carry it.

Two things are told the agent about it, each written as a `told` event of `what: prompt`:

- When the prompt the user just submitted is the run's and the run, which has a `start` task, has not begun, the context of that `UserPromptSubmit` says so after the rules: `Cookbook P takes this prompt as the words its run starts from, and leads from here: do not start on it yourself. End your turn now; rook hands you the cookbook's first step.` So the agent does not do the work on its own before the program's first step, which reads the words through `prompt`.
- When the program never reads `prompt` (`RunaBin::reads_prompt`), the agent is told the prompt itself once, so the words are not lost: with the rules at the first `UserPromptSubmit` whose prompt is another, or else before the first step a Stop hands it, as `This run of cookbook P was started with these words, which its steps do not quote; keep them in mind as you carry the steps out:` and the prompt. A prompt the agent was given as its own first message (the session's first prompt, or a spawn's text that is also the run's prompt) is never told again, and nothing is told at `SessionStart`, as the first message may still be on its way.

## Claude Code

| Event | Input | What the run does | Prints |
|---|---|---|---|
| `SessionStart` (any `source`, `compact` included) | `context`, session start | tells the agent the rules in force: the program's, then each running task's, outermost first | `{"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": "Standing rules of cookbook P:\n- …"}}`, or nothing when there are none |
| `UserPromptSubmit` | `context` with `prompt` | takes the prompt as the run's when the run waits for one ([above](#the-runs-prompt)); queues the `on prompt` handlers whose text the prompt contains, lets `on idle` fire again, and tells the rules the first time this session, else what changed in them since, with what the run's prompt asks to tell | the same, with `"hookEventName": "UserPromptSubmit"`; nothing when there is nothing new |
| `PostToolUse` | `tool` | queues `on edit` handlers for an `Edit`, `Write`, `MultiEdit` or `NotebookEdit` whose `file_path` (or `notebook_path`, `path`), made relative to the project, matches; `on command` handlers for a `Bash` whose `command` matches. A handler is queued once for each path or command that sets it off, in order, unless it already waits with that same subject; queued handlers run one after another, each to its end, before the task's next instruction. A call from a subagent (`agent_id`) queues them in that subagent's job | nothing |
| `Stop` | `turn_ended`, with the tokens the turn used | takes the step the agent was on as done, or the answer it gave; runs everything that needs no agent, the handlers due first; hands over the next step, question or wait. An unanswered question is asked again, three times, then its task ends on an error | `{"decision": "block", "reason": "<the step>"}`, plus `"systemMessage": "cookbook warning: …"` for each `warn` since; nothing when the program has nothing for the agent |
| `SubagentStop` | `subagent_turn_ended` | the first time, finds the job in the subagent's prompt (`[rook job jN of cookbook P]`, in the first 64 KiB of `agent_transcript_path`) and attaches it; then moves the job's thread on as `Stop` does the session's. A job that ends having returned nothing takes the subagent's `last_assistant_message` as its result | as `Stop`, for the subagent |
| anything else | | nothing | nothing |

## Codex

| Event | Input | What the run does | Prints |
|---|---|---|---|
| `SessionStart`, `UserPromptSubmit` | `context` | as for Claude Code | as for Claude Code |
| `PostToolUse` | `tool` | `on edit` for `apply_patch`, once for each file its patch adds, updates or deletes (`*** Update File: path`), or the path it names; `on command` for `shell` and `exec_command`, whose `command` or `cmd` may be an array, joined by spaces; but a command that applies a patch (`["apply_patch", "*** Begin Patch…"]`, or `apply_patch <<'EOF'` in a script) is an `on edit` of each file the patch touches, not a command | nothing |
| `Stop` | `turn_ended` | as for Claude Code | as for Claude Code, `systemMessage` included: Codex's Stop output takes one (its schema, as of codex-cli 0.163, has `systemMessage` beside `decision` and `reason`, and shows it as a warning entry of the hook's run) |
| `SubagentStop` | | Codex has no subagents runa-rt drives: `async run` runs its task in turn, as `run` would, its name holding the job all the same | nothing |

## What the agent is told

Steps, questions and waits are rook-caw's texts, word for word, but for the answer command:

    [cookbook P, line L] <step>

    When this is done, end your turn; rook hands you the cookbook's next step.

    [cookbook P, line L] Judge this, from what you know and can check now: <question>

    Answer with: runa-rt answer yes --why "<your reason>"  (or: runa-rt answer no --why "<your reason>")
    Then end your turn.

A step, question or wait in a file other than the cookbook's entry names the file before the line, as the runa-bin's `sources` name it (its path from the cookbook root, `@<dependency>/<path>` for a dependency's):

    [cookbook P, optimize/diagnose.runa line L] <step>

so a reader matches `\[cookbook (?<cookbook>[^,\]]+), (?:(?<file>[^\]]+) )?line (?<line>\d+)\] `; a program of one file, and the entry of a cookbook, keep `[cookbook P, line L]`.

with `--item "<first>" --item "<second>" ... --why` (or `--none`) for a list, opening "List these" in place of "Judge this", and `--text "<your answer>" --why` for text, opening "Answer this"; the command is the running runa-rt's full path when the hook runs as runa-rt (`Machine::answer_command`), so an agent whose shell lacks it on its PATH still reaches it; a subagent's carry `--job jN`, and a run in no session (a fork not given one) `--run R`. `runa-rt answer` finds the session itself: `--session` or `--run` when given, else `RUNA_RT_SESSION`, else the session the hooks last saw in the caller's tmux pane (`TMUX` and `TMUX_PANE`; every hook of a run and `run start` note it under `panes/` in the state directory), else `ROOK_AGENT_ID`. `status`, `events`, `debug` and the other commands that take a run find it the same way. Rule notices ("Task T begins; until it ends, also keep to: …", "Task T has ended; these rules no longer apply: …") come before the step they go with. A module's own top-level rules are compiled into the rules of each of its tasks, so they are told as its first task begins and lifted as its last ends; a rule already in force through a task running below is not told again as a task begins, nor lifted as one ends, and the rules told as a session starts name each rule once, under the outermost task that holds it. `runa-rt answer` prints `Answer recorded. End your turn; rook moves the cookbook on.`, or exits 1 with why on stderr (`this question wants yes or no: …`, `the cookbook is not waiting on an answer from you now`).

## What differs from rook-caw

| rook-caw | runa-rt | Why |
|---|---|---|
| A queued handler ran only once the stack was empty, after the running task had ended | A handler runs before the next instruction once its event is queued, then the task goes on | The language docs: "A handler that fires while a task is running runs before the task's next step" |
| The start task ran before the `on start` handlers | `on start` handlers run first, then the start task | The execution model: "the `on start` handlers run, then the `start` task" |
| A run began on the first hook whose tmux pane followed a cookbook, and began again when the pane moved to another | `runa-rt run start` begins one, and makes it the session's; hooks never read tmux | The runtime core knows nothing of tmux; rook-client reads the pane's cookbook and calls `run start` for it, and again when the pane takes another |
| `rook-caw answer` found the session from the agent's pane | So does `runa-rt answer`, from the pane the hooks saw the session in, and `--session` or `--run` still choose another | Agents keep a short command; the pane is read from the environment the hook and the agent share, not from tmux |
| A defer read its variables as they were when it ran | A defer reads the values they had when `defer` ran, and `error` as it runs | runa-bin's `capture`, as the language notes decide (Go's semantics: each `for` round's defer keeps its own item) |
| A `{name}` that did not resolve was left in the text | runa-cc refuses it; at run time an unset slot is a runtime error that ends the frame through its defers | References are checked at compile time |
| `stop` | `return`; `warn` is new and shown to the user as a Claude Code `systemMessage` | The language changed |
| A trace line per event, texts trimmed to 2,000 characters, and a `caw` event to roost for each | An event log that keeps everything in full (command output still cut to its last 20,000 characters) and sends nothing to roost | The log is the source of truth and must replay; rook-link reads each run's log and sends roost a short `program` event for each line |
| `while` tested its condition, then counted the round | Counts the round, then tests the condition | runa-bin's `round`; the rounds a loop runs are the same |
| Going past 1,000 statements set the status to `error` | Status `failed` with the reason, a `run_failed` event; later hooks do nothing | |
| No lock: an asynchronous `PostToolUse` could lose a `Stop`'s update | Each input is applied under the run's lock | |
| A job whose subagent ended a turn with no step left for it, before its task ended, failed with "the subagent stopped before its task ended" | Kept, but it no longer happens: a job's thread always has a step, a question, a reminder or its end for its subagent | |
| Debugger: line breakpoints, `step`, `continue`, `pause`, `set` (any name, even a new one), `answer`, `inspect` | Also `ask`, event and watch breakpoints, `next`, `finish`, `delete`, `info`, `backtrace`, `print`; `set` takes only a name the source map says can be read where the frame is | The plan for runa-gdb |
| Codex: `exec_command`'s `command` only; `apply_patch` edits matched only a named path | Also `cmd`, and the paths in the patch, also of a patch applied through `shell` or `exec_command` | Codex's tool inputs |
| A handler already queued was not queued again, whatever set it off | Queued once for each subject; only the same subject already waiting is not queued again | The language docs: a handler runs "each time its event happens" |
| `~/.local/state/rook/caw/<session>.json` and `.trace.jsonl` | `~/.local/state/runa-rt/runs/<run>/` (`program.runabin`, `events.jsonl`, `state.json`, `lock`) and `sessions/<session>` | A run is no longer one per session: forks share a program and have their own logs |

## Tokens

`turn_ended` carries the tokens the turn used, for `runa-rt diff`: the payload's `usage` when it has one, else what the session's transcript (`transcript_path`) records past where the run's last `Stop` read it, kept in `runs/<run>/tokens.json`. The run's first hook with a transcript only notes where it ends, so tokens spent before the run began are not counted. For Claude Code that is each assistant message's `input_tokens`, `cache_creation_input_tokens`, `cache_read_input_tokens` and `output_tokens`, a message written over several lines counted once; for Codex, how far the last `token_count` event's `total_token_usage.total_tokens` has grown. A subagent's tokens, in a transcript of its own, are not counted.

## The agent's record

Every hook of a run also keeps, in `runs/<run>/agent.json`, where the agent keeps its conversation and memory: `{"harness", "transcript", "cwd", "config_dir", "subagents": {"<agent_id>": "<transcript>"}}`, from the payload's `transcript_path` and `cwd`, a subagent hook's `agent_id` and `agent_transcript_path`, and the hook's environment (`CLAUDE_CONFIG_DIR`, else `~/.claude`; `CODEX_HOME`, else `~/.codex`). A later hook's fields replace the kept ones and its subagents join them; the file is written whole or not at all, only when it changes, and one that cannot be written is logged without failing the hook. It is a side file like `tokens.json`, not part of the event log; `runa-rt agent-context` reads it ([data-flow.md](data-flow.md#the-agents-context-and-memory)). A hook fired with `ROOK_AGENT_COPY` set, as a copy of the agent the debugger's `agentAsk` makes fires them ([debugger.md](debugger.md#asking-a-copy-of-the-agent)), does nothing at all.
