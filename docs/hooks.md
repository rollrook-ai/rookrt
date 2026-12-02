# Hooks

`runa-rt hook <claude|codex> [EVENT]` takes one hook payload on stdin, moves the run its session drives (`session_id` in the payload, mapped to a run by `runa-rt run start --session`), and prints what the harness expects, or nothing. A hook never fails the agent: it always exits 0, prints nothing when the session drives no run or the payload is not a JSON object, and writes any failure to `runa-rt.log` in the state directory. EVENT defaults to the payload's `hook_event_name`.

Before the event's own input, a hook whose harness, or whose payload's `model`, differs from what the run knows writes a `harness` input, which `agent.harness`, `agent.model` and `Async` read.

## Run arguments

A run of a program whose start task (the task `Start(...)` names) takes parameters is launched with their values, as text: `runa-rt run start --args '{"version": "2.4", "count": "3", "files": ["a", "b"], "signed": true}'`, else the same JSON in `RUNA_RT_ARGS`. A JSON string is taken as it is and any other JSON value as its JSON text (`["a", "b"]`, `true`), so both spellings above give the same run. As the run starts, each text is read by its parameter's annotation (`Machine::start_arguments`, runa-eval's `parse_argument`): `int` and `float` as numbers, `bool` from `true` or `false`, `list`, `dict` and `tuple` as JSON, a union by each of its types in order, a `Literal` by matching one of its values; a parameter with no annotation stays `str`. A parameter left out takes its default. The launch is refused, and no run made, for a parameter with no default left out (`task release takes version; give it a value`), a text its type does not read or a value that does not hold to its annotation (`task release takes count, and the value given does not do: 'three' is not an int`), a name the task does not take (`task release takes no parameter flag; it takes version, count`), or arguments for a program that starts no task. The `start` input keeps the texts, so a replay reads them again.

`runa-rt run params --program F` prints the start task and its parameters, for whoever asks for the values: `{"task": "release", "params": ["version", "count"], "parameters": [{"name": "version", "type": "str", "default": null}, {"name": "count", "type": "int", "default": "2"}]}`, each parameter's `type` its annotation as Python writes it (`list[str]`, `int | None`; `null` when it has none) and its `default` as a Python literal (`null` for none); `task` is `null` and the lists empty for a program that starts none. rook-client's picker asks for each in turn, showing its type and its default (`count (int, empty for 2): `), and leaves a parameter with a default at its default on an empty line ([rook's cookbooks](../host/docs/cookbooks.md)).

## The run's prompt

Every run has a prompt, the words it starts from, which its program reads as `prompt` ([runa-cc's language notes](https://github.com/rollrook-ai/runa-cc/blob/main/docs/language-notes.md)). It is given at launch with `runa-rt run start --prompt "<text>"`, or `--prompt-file <path>` for a long one (`-` reads standard input), else taken from `RUNA_RT_PROMPT`, which rook-link sets for a session it starts from a spawn ([rook's runa.md](../host/docs/runa.md#running-a-program)). A run launched with none takes the first prompt the session's user submits before the run has begun (`UserPromptSubmit`), and writes `prompt_set` (`by: first_prompt`); one that begins running before any prompt arrives, as at a Stop with no prompt before it, has an empty prompt (`by: none`). Under the debugger, a run stopped at entry has not begun, and `runa-rt debug prompt "<text>"` or the protocol's `setPrompt` gives it one ([debugger.md](debugger.md)). Once the run has begun its prompt is fixed: later prompts are only prompts, which `@OnPrompt` handlers read as `subject`. `start` inputs are unchanged: `--args` and `RUNA_RT_ARGS` give the start task's parameters, and the prompt is apart from them. The state keeps it as `prompt` and `prompt_by` ([state.md](state.md)), `runa-rt status` shows it, and `status --json` and the debugger's `inspect` carry it.

Two things are told the agent about it, each written as a `told` event of `what: prompt`:

- When the prompt the user just submitted is the run's and the run, whose program starts a task, has not begun, the context of that `UserPromptSubmit` says so after the rules: `Cookbook P takes this prompt as the words its run starts from, and leads from here: do not start on it yourself. End your turn now; rook hands you the cookbook's first step.` So the agent does not do the work on its own before the program's first step, which reads the words through `prompt`.
- When the program never reads `prompt` (`RunaBin::reads_prompt`), the agent is told the prompt itself once, so the words are not lost: with the rules at the first `UserPromptSubmit` whose prompt is another, or else before the first step a Stop hands it, as `This run of cookbook P was started with these words, which its steps do not quote; keep them in mind as you carry the steps out:` and the prompt. A prompt the agent was given as its own first message (the session's first prompt, or a spawn's text that is also the run's prompt) is never told again, and nothing is told at `SessionStart`, as the first message may still be on its way.

## Claude Code

| Event | Input | What the run does | Prints |
|---|---|---|---|
| `SessionStart` (any `source`, `compact` included) | `context`, session start | tells the agent the rules in force: the program's, then each running task's, outermost first | `{"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": "Standing rules of cookbook P:\n- …"}}`, or nothing when there are none |
| `UserPromptSubmit` | `context` with `prompt` | takes the prompt as the run's when the run waits for one ([above](#the-runs-prompt)); queues the `@OnPrompt` handlers whose text the prompt contains (all of them for one given none), lets `@OnIdle` handlers fire again, and tells the rules the first time this session, else what changed in them since, with what the run's prompt asks to tell | the same, with `"hookEventName": "UserPromptSubmit"`; nothing when there is nothing new |
| `PostToolUse` | `tool` | queues `@OnEdit` handlers for an `Edit`, `Write`, `MultiEdit` or `NotebookEdit` whose `file_path` (or `notebook_path`, `path`), made relative to the project, matches; `@OnCommand` handlers for a `Bash` whose `command` matches. A handler is queued once for each path or command that sets it off, in order, unless it already waits with that same subject; queued handlers run one after another, each to its end, before the task's next instruction. A call from a subagent (`agent_id`) queues them in that subagent's job | nothing |
| `Stop` | `turn_ended`, with the tokens the turn used | takes the step the agent was on as done, or the answer it gave; runs everything that needs no agent, the handlers due first; hands over the next step, question or wait. An unanswered question is asked again, three times, then raises a failure ([below](#what-the-agent-is-told)) | `{"decision": "block", "reason": "<the step>"}`, plus `"systemMessage": "cookbook warning: …"` for each `Warn` since; nothing when the program has nothing for the agent |
| `SubagentStop` | `subagent_turn_ended` | the first time, finds the job in the subagent's prompt (`[rook job jN of cookbook P]`, in the first 64 KiB of `agent_transcript_path`) and attaches it; then moves the job's thread on as `Stop` does the session's. A job that ends having returned nothing takes the subagent's `last_assistant_message` as its result | as `Stop`, for the subagent |
| anything else | | nothing | nothing |

## Codex

| Event | Input | What the run does | Prints |
|---|---|---|---|
| `SessionStart`, `UserPromptSubmit` | `context` | as for Claude Code | as for Claude Code |
| `PostToolUse` | `tool` | `@OnEdit` for `apply_patch`, once for each file its patch adds, updates or deletes (`*** Update File: path`), or the path it names; `@OnCommand` for `shell` and `exec_command`, whose `command` or `cmd` may be an array, joined by spaces; but a command that applies a patch (`["apply_patch", "*** Begin Patch…"]`, or `apply_patch <<'EOF'` in a script) is an edit of each file the patch touches, not a command | nothing |
| `Stop` | `turn_ended` | as for Claude Code | as for Claude Code, `systemMessage` included: Codex's Stop output takes one (its schema, as of codex-cli 0.163, has `systemMessage` beside `decision` and `reason`, and shows it as a warning entry of the hook's run) |
| `SubagentStop` | | Codex has no subagents runa-rt drives: `Async` runs its task in turn, as a call would, the `Job` it gives holding the job all the same | nothing |

## What the agent is told

Steps, questions and waits are rook-caw's texts, word for word, but for the answer command and the question forms rook-caw did not have. A step (`Do`):

    [cookbook P, line L] <step>

    When this is done, end your turn; rook hands you the cookbook's next step.

A question opens by what it takes, then gives the command that answers it:

    [cookbook P, line L] Judge this, from what you know and can check now: <question>

    Answer with: runa-rt answer yes --why "<your reason>"  (or: runa-rt answer no --why "<your reason>")
    Then end your turn.

| Question | Opens | Then | Answer with |
|---|---|---|---|
| `Ask` (`bool`) | `Judge this` | | `runa-rt answer yes --why "<your reason>"` or `no` |
| `AskText` (`str`) | `Answer this` | | `--text "<your answer>" --why …` |
| `AskList` (`list[str]`) | `List these` | | `--item "<first>" --item "<second>" ... --why …`, or `--none --why …` for none |
| `AskChoice(q, options)` (`str`) | `Choose one option for this` | `The options: "a", "b"` | `--choice "<one of the options>" --why …` |
| `AskWindow(q, among=…)` (`Window \| None`) | `Pick the window this asks for` | `The windows, by number:` and `1. the window <title> of <app>`, … | `--window <its number> --why …`, or `--none --why …` when none fits |
| `AskWindows(q, among=…)` (`list[Window]`) | `Pick the windows this asks for` | as for `AskWindow` | `--window <a number> --window <another> ... --why …`, or `--none` |
| `AskWindow` or `AskWindows` with no `among` | as above | `Pick among the windows on the screen.` | `--app "<its app>" --title "<its title>" --why …` (repeated, in pairs, for windows), or `--none` |

`--text` also answers a choice; `--choice` and `--text` cannot both be given. A step or question whose `on=` names windows adds `For this turn you have computer use on exactly these windows, and no others: the window <title> of <app>; …`.

A choice answered with none of its options is asked again as the turn ends, the answer quoted first: `[cookbook P, line L] "major" is not one of the options; answer with one of them. Choose one option for this, …`. A question the agent ended its turn without answering is asked again with `You have not answered yet.` before it. A rejected choice counts as an unanswered turn: after three reminders the question is not asked again, and the instruction raises `Failure("the question on line L went unanswered")`, which a `try` around the question can catch; else it fails the task as any failure does ([event-log.md](event-log.md#effects)).

A step, question or wait in a file other than the cookbook's entry names the file before the line, as the runa-bin's `sources` name it (its path from the cookbook root, `@<dependency>/<path>` for a dependency's):

    [cookbook P, optimize/diagnose.runa line L] <step>

so a reader matches `\[cookbook (?<cookbook>[^,\]]+), (?:(?<file>[^\]]+) )?line (?<line>\d+)\] `; a program of one file, and the entry of a cookbook, keep `[cookbook P, line L]`.

The command is the running runa-rt's full path when the hook runs as runa-rt (`Machine::answer_command`), so an agent whose shell lacks it on its PATH still reaches it; a subagent's carry `--job jN`, and a run in no session (a fork not given one) `--run R`. `runa-rt answer` finds the session itself: `--session` or `--run` when given, else `RUNA_RT_SESSION`, else the session the hooks last saw in the caller's tmux pane (`TMUX` and `TMUX_PANE`; every hook of a run and `run start` note it under `panes/` in the state directory), else `ROOK_AGENT_ID`. `status`, `events`, `debug` and the other commands that take a run find it the same way. Rule notices ("Task T begins; until it ends, also keep to: …", "Task T has ended; these rules no longer apply: …") come before the step they go with. A rule's text is an expression, evaluated and shown as text each time it is told; one that raises is told as `(this rule could not be shown: …)`. A module's own top-level rules are compiled into the rules of each of its tasks, so they are told as its first task begins and lifted as its last ends; a rule already in force through a task running below is not told again as a task begins, nor lifted as one ends, and the rules told as a session starts name each rule once, under the outermost task that holds it. `runa-rt answer` prints `Answer recorded. End your turn; rook moves the cookbook on.`, or exits 1 with why on stderr (`this question wants yes or no: …`, `the cookbook is not waiting on an answer from you now`).

A skill in a step, a question or a rule (an f-string field holding a `Skill`) is named to the agent as `the skill NAME, at .claude/skills/NAME/SKILL.md`, the folder its harness finds installed skills in from the project: `.agents/skills` when the agent runs in Codex, `.claude/skills` in Claude Code or a harness not yet named. A `Job` shows as its result and a `Window` as `the window <title> of <app>`; `None` shows as nothing. `print(...)` goes to the log as `printed` and never reaches the agent.

## Windows

`GetWindows(app)`, `GetWindow(app, title=…)` and `StageWindows()` ask a window host, without the agent; `AskWindow` and `AskWindows` asked among them give the agent numbered choices. The host is what the shell gives (`Shell::window_host`, a `WindowHost`). On a Mac where RollRook runs it is RollRook's (`RollRookClient`, the client of every request to RollRook): `SystemShell` finds RollRook's control socket (`~/Library/Application Support/RollRook/control.sock`, or the one `RUNA_RT_WINDOW_SOCKET` names) and asks each query over it, one connection a query, held to five seconds: a line `{"windows": {"query": {"app": {"name": "Safari"}}}}` (or `{"front": {"app": …, "title": …}}`, or `{"stage": {}}`), answered with `{"windows": {"listWindows": [{"id", "app", "title"}, …]}}` or `{"failure": {"message": …}}`, as RollRook's `ControlRequest.windows` and `ControlMessage.windows` are written. Elsewhere, and while RollRook is not running, a window query raises `Failure("no window host here")`, which a `try` can catch. A replay or a fork gives each query the windows the log's `windows_found` recorded, in order (`RecordedWindows`), so it finds what the run found and asks no host. `AskWindow` and `AskWindows` with no `among`, and `on=` with a window such a question gave, need no host: the agent picks by app and title, and a window it names that way has an empty `id`.

## RollRook

The calls of `rollrook` (`Notify`, `AskUser`, `ListEvents`, `ListMail`, `ReadMail`; [runa-cc's RollRook](https://github.com/rollrook-ai/runa-cc/blob/main/docs/python-syntax.md#rollrook)) go to RollRook as the window queries do: the shell's `Shell::rollrook_host`, a `RollRookHost`, which on a Mac where RollRook runs is the same `RollRookClient` on the same socket. The `rollrook` instruction reads its arguments by parameter (raising `TypeError` or `ValueError` for one RollRook would refuse: a level not `info`, `warning` or `error`, `days` outside 1 to 366, `limit` outside 1 to 200, an `id` that is not a number), then sends one line, with the run as its sender (`{"runId", "cookbook", "line"}`), as RollRook's `ControlRequest` is written:

| Call | Request | Answer |
|---|---|---|
| `Notify(title, body, level)` | `{"programNotify": {"notification": {"sender", "title", "body", "level"}}}` | `{"done": {}}`; the program gets `None` |
| `AskUser(question, choices)` | `{"programAskUser": {"question": {"sender", "text", "listChoices"}}}` (`listChoices` `null` for an answer in the user's own words) | `{"userAnswer": {"text": "…"}}`, a `str` |
| `ListEvents(days)` | `{"programMail": {"sender", "query": {"events": {"days"}}}}` | `{"programRecords": {"listRecords": [{…}, …]}}`, a `list` of `dict[str, str]`, each record's keys in sorted order |
| `ListMail(query, limit, unread)` | `{"programMail": {"sender", "query": {"search": {"text", "limit", "isUnreadOnly"}}}}` | as `ListEvents` |
| `ReadMail(id)` | `{"programMail": {"sender", "query": {"message": {"id"}}}}` | a `programRecords` of one record, the `dict[str, str]` |

Any request may be answered `{"failure": {"message": …}}` instead, raised as `Failure(message)`: `the user declined to answer` when the user skips a question, or why RollRook could not read the mail. Where RollRook is not running, and where the shell has no RollRook, a call raises `Failure("no RollRook here")`, which a `try` can catch. Every call, answered or failed, writes a `rollrook_called` event ([event-log.md](event-log.md)), and a replay or a fork gives each call, in order, what that event recorded (`RecordedRollRook`), so it asks RollRook nothing.

A read or a notification waits a minute at most for RollRook. `AskUser` waits as long as the user takes: the hook that runs the instruction holds the run's lock and its connection to RollRook until the answer comes, so the agent's turn does not end before it. Ending that hook (stopping the agent or the run) closes the connection, and RollRook takes the question back. The harness's own limit on a hook bounds the wait (Codex's is 600 seconds for a hook that names none; Claude Code has a default of its own): a hook killed at its limit leaves the run where it was, and the next `Stop` asks again.

## The step budget

Only `Do`, the questions and `Wait` hand the agent a turn; everything between two of them runs at once, within a budget of 1,000,000 evaluation steps (runa-eval's `Budget::BUDGET_STEPS`: one per expression node and per item a built-in, method or comprehension walks, and one per instruction). Past it the instruction raises `Failure("the program computed too long without a step")`, which a `try` can catch, and the budget is filled again so the program can handle it. The fourth time the budget runs out between two turns (`Machine::MACHINE_BUDGET_REFILLS_MAX` is 3), or once more than 5,000,000 instructions have run between two turns (`Machine::MACHINE_INSTRUCTIONS_MAX`), the run fails instead (`run_failed`), whatever the program catches. A `str` is bounded at 10 MB and a `list`, `dict` or `tuple` at 100,000 items, past which runa-eval raises a failure of its own.

## What differs from rook-caw

| rook-caw | runa-rt | Why |
|---|---|---|
| A queued handler ran only once the stack was empty, after the running task had ended | A handler runs before the next instruction once its event is queued, then the task goes on | The language docs: "A handler that fires while a task is running runs before the task's next step" |
| The start task ran before the `on start` handlers | `@OnStart` handlers run first, then the start task | The execution model: the start handlers run, then the task `Start` names |
| A run began on the first hook whose tmux pane followed a cookbook, and began again when the pane moved to another | `runa-rt run start` begins one, and makes it the session's; hooks never read tmux | The runtime core knows nothing of tmux; rook-client reads the pane's cookbook and calls `run start` for it, and again when the pane takes another |
| `rook-caw answer` found the session from the agent's pane | So does `runa-rt answer`, from the pane the hooks saw the session in, and `--session` or `--run` still choose another | Agents keep a short command; the pane is read from the environment the hook and the agent share, not from tmux |
| A defer read its variables as they were when it ran | An inline `Defer(f, …)` reads copies of its arguments as they were when `Defer` ran (each `for` round's defer keeps its own item); a block `@Defer` reads the frame's variables as they are when it runs, and `error` | runa-bin's `capture` |
| A `{name}` that did not resolve was left in the text | Only f-strings interpolate, and runa-cc refuses a name that resolves to nothing; at run time reading a variable not yet written raises `Failure`, which a `try` can catch, else the task ends failed through its defers and its caller raises the failure again at its call | References are checked at compile time; failures propagate as in Python |
| `stop` | `return`; `Warn` is new and shown to the user as a Claude Code `systemMessage`; `print` writes to the log only | The language changed |
| A trace line per event, texts trimmed to 2,000 characters, and a `caw` event to roost for each | An event log that keeps everything in full (command output still cut to its last 20,000 characters) and sends nothing to roost | The log is the source of truth and must replay; rook-link reads each run's log and sends roost a short `program` event for each line |
| `while` tested its condition, then counted the round | Counts the round, then tests the condition | runa-bin's `round`; the rounds a loop runs are the same |
| Going past 1,000 statements set the status to `error` | Going past the step budget raises a failure the program can catch; past what [the step budget](#the-step-budget) allows, and when the start task or a handler ends failed, the status is `failed` with the reason and a `run_failed` event; later hooks do nothing | |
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
