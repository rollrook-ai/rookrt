use crate::app::{App, CliError};
use crate::cli::Harness;
use crate::tokens::TokenMeter;
use runa_rt_core::{
    AgentAsk, AgentHarness, AgentRecord, Input, OpenRun, Reply, RunState, SubagentTurn,
};
use serde_json::{Value as Json, json};
use std::io::{Read, Seek, SeekFrom};
use std::time::{Duration, Instant};

/// One hook firing: the harness, its event and its payload, mapped onto the run its session drives.
pub struct Hook {
    harness: Harness,
    event: String,
    payload: Json,
}

impl Hook {
    /// The event a session starts, or starts over, with.
    pub const HOOK_SESSION_START: &'static str = "SessionStart";
    /// The event the user's prompt arrives with.
    pub const HOOK_PROMPT: &'static str = "UserPromptSubmit";
    /// The event a tool call has finished with.
    pub const HOOK_TOOL_DONE: &'static str = "PostToolUse";
    /// The event the agent ends a turn with.
    pub const HOOK_STOP: &'static str = "Stop";
    /// The event a subagent ends a turn with.
    pub const HOOK_SUBAGENT_STOP: &'static str = "SubagentStop";
    /// How long a hook waits on the clock in all, in seconds, before it hands the agent the wait to
    /// hold instead: under the minute a harness gives a hook at the least.
    pub const HOOK_WAIT_SECONDS: u64 = 50;
    /// The environment variable that sets how long a hook waits on the clock, in seconds.
    pub const HOOK_WAIT_ENV: &'static str = "RUNA_RT_HOOK_WAIT";
    /// The prompt rook-link types into an idle agent's pane once its run's time has come: not the
    /// user's, it moves the run on by the clock and hands the agent what comes of it.
    pub const HOOK_WAKE_PROMPT: &'static str = "[rook] a cookbook timer is due";
    /// What the agent woke by rook is told when nothing of its run is for it by then.
    pub const HOOK_WAKE_NOTHING: &'static str =
        "[rook] Nothing of the cookbook is for you now. End your turn.";
    /// The payload field a host that names the session itself gives the harness's own id for it in.
    pub const HOOK_HARNESS_SESSION: &'static str = "harness_session_id";
    /// How much of a subagent's transcript is read for the job its prompt names.
    pub const HOOK_TRANSCRIPT_HEAD_BYTES: u64 = 64 * 1024;
    /// How much of the end of an Antigravity transcript is read for its last steps.
    pub const HOOK_TRANSCRIPT_TAIL_BYTES: u64 = 256 * 1024;
    /// What an Antigravity conversation another agent started begins with, before that agent's id.
    pub const HOOK_AGY_SENDER_MARK: &'static str = " sender=";
    /// What marks a message from another agent in an Antigravity conversation.
    pub const HOOK_AGY_MESSAGE_MARK: &'static str = "[Message] ";
    /// The Antigravity transcript step the user's prompt is.
    pub const HOOK_AGY_USER_STEP: &'static str = "USER_INPUT";
    /// The Antigravity transcript step a model call answers with.
    pub const HOOK_AGY_MODEL_STEP: &'static str = "PLANNER_RESPONSE";
    /// The length of a conversation's id, a UUID as text.
    pub const HOOK_AGY_ID_CHARS: usize = 36;
    /// The event Antigravity fires before each model call; its first of a turn carries the prompt.
    pub const HOOK_AGY_INVOCATION: &'static str = "PreInvocation";
    /// Antigravity's payload fields, by the names Claude Code gives them.
    pub const HOOK_AGY_FIELDS: [(&'static str, &'static str); 5] = [
        ("session_id", "conversationId"),
        ("hook_event_name", "hookEventName"),
        ("transcript_path", "transcriptPath"),
        ("model", "modelName"),
        ("prompt", "lastUserInput"),
    ];

    /// A hook from its payload, the event given or else the payload's own. Antigravity's payload
    /// is read as Claude Code's: its fields by their names (`conversationId` as `session_id`), its
    /// tool call as `tool_name` and `tool_input`, and the first model call of a turn
    /// (`PreInvocation` with `invocationNum` 0) as the prompt arriving.
    pub fn new(harness: Harness, event: Option<String>, payload: Json) -> Hook {
        let payload = if harness == Harness::Agy {
            Hook::agy_shaped(payload)
        } else {
            payload
        };
        let mut event = event.unwrap_or_else(|| Hook::text(&payload, "hook_event_name"));
        if harness == Harness::Agy
            && event == Hook::HOOK_AGY_INVOCATION
            && payload["invocationNum"].as_u64() == Some(0)
        {
            event = Hook::HOOK_PROMPT.to_string();
        }
        Hook {
            harness,
            event,
            payload,
        }
    }

    /// An Antigravity payload with Claude Code's names added for what it says; a field already
    /// named so is kept.
    fn agy_shaped(payload: Json) -> Json {
        let Json::Object(mut map_payload) = payload else {
            return payload;
        };
        for (name, agy_name) in Hook::HOOK_AGY_FIELDS {
            if !map_payload.contains_key(name)
                && let Some(value) = map_payload.get(agy_name).cloned()
            {
                map_payload.insert(name.to_string(), value);
            }
        }
        if let Some(call) = map_payload.get("toolCall").cloned() {
            map_payload
                .entry("tool_name")
                .or_insert_with(|| call["name"].clone());
            map_payload
                .entry("tool_input")
                .or_insert_with(|| call["args"].clone());
        }
        Json::Object(map_payload)
    }

    /// Read a payload from stdin; anything that is not a JSON object reads as an empty one.
    pub fn read_payload() -> Json {
        let mut text = String::new();
        if std::io::stdin().read_to_string(&mut text).is_err() {
            return json!({});
        }
        match serde_json::from_str::<Json>(&text) {
            Ok(payload) if payload.is_object() => payload,
            _ => json!({}),
        }
    }

    /// Move the session's run on as the hook says, and say what the harness is to be told. A copy
    /// of an agent made to answer a debugger's question ([`AgentAsk::ASK_COPY_ENV`] set) moves
    /// nothing.
    ///
    /// # Returns
    ///
    /// The JSON to print, or empty text for nothing.
    ///
    /// # Errors
    ///
    /// A [`CliError`] when the run cannot be opened or kept; the caller logs it and prints nothing,
    /// as a hook never fails the agent.
    pub fn handle(&self, app: &App) -> Result<String, CliError> {
        let session_id = Hook::text(&self.payload, "session_id");
        if session_id.is_empty() || std::env::var_os(AgentAsk::ASK_COPY_ENV).is_some() {
            return Ok(String::new());
        }
        let Some(run_id) = app.store().run_of_session(&session_id)? else {
            if let Some(subagent) = self.agy_subagent() {
                return subagent.handle(app);
            }
            return Ok(self.woken(Reply::default()));
        };
        if let Some(other) = self.other_agent(app, &run_id)? {
            return other.handle(app);
        }
        app.note_pane(&session_id);
        let mut run = app.store().open(&run_id)?;
        self.note_agent(app, &run_id);
        let tokens = self.turn_tokens(app, &run_id);
        let Some(input) = self.input(run.machine.state(), tokens) else {
            return Ok(self.woken(Reply::default()));
        };
        let model = Some(Hook::text(&self.payload, "model")).filter(|model| !model.is_empty());
        let harness = Some(self.harness.name().to_string());
        let state = run.machine.state();
        if state.harness != harness || (model.is_some() && state.model != model) {
            let model = model.or_else(|| state.model.clone());
            app.apply(&mut run.machine, Input::Harness { harness, model })?;
        }
        let reply = app.apply(&mut run.machine, input)?;
        run.commit()?;
        let reply = self.wait_on_clock(app, &run_id, run, reply)?;
        if self.is_wake() {
            return Ok(self.woken(reply));
        }
        Ok(self.output(&reply))
    }

    /// The hook as another agent's than the session's own, when the host that runs the hooks names
    /// the session itself and puts the harness's own id for it in `harness_session_id`, as RollRook
    /// does for Raven's conversations: one session of the host's may then hold several of the
    /// harness's, as an Antigravity subagent's conversation fires its hooks under its own id. The
    /// first harness session a run's hooks carry is its agent's, noted in the run's `agent.json`
    /// (`harness_session`) and attached to the run, so the harness's own id finds the run too; a
    /// later one is the agent's when its hook carries the user's words (`prompt`), as a new
    /// conversation the host starts for the session does, and is noted and attached in its place,
    /// the one before let go of. Any other is
    /// handed back with the harness's own id as its session, for runa-rt to take as the harness
    /// gave it: a subagent's, or nothing to the run.
    ///
    /// # Errors
    ///
    /// A [`CliError`] when the harness session cannot be attached to the run.
    fn other_agent(&self, app: &App, run_id: &str) -> Result<Option<Hook>, CliError> {
        let harness_session = Hook::text(&self.payload, Hook::HOOK_HARNESS_SESSION);
        if harness_session.is_empty() || harness_session == Hook::text(&self.payload, "session_id")
        {
            return Ok(None);
        }
        let noted = app
            .store()
            .agent_record(run_id)
            .and_then(|record| record.harness_session);
        if noted.as_deref() == Some(harness_session.as_str()) {
            return Ok(None);
        }
        let has_words = !Hook::text(&self.payload, "prompt").trim().is_empty();
        if noted.is_none() || has_words {
            if let Some(noted) = &noted {
                app.store().detach(noted, run_id)?;
            }
            app.store().attach(&harness_session, run_id)?;
            let record = AgentRecord {
                harness_session: Some(harness_session),
                ..AgentRecord::default()
            };
            if let Err(error) = app.store().keep_agent_record(run_id, &record) {
                app.log(&format!(
                    "could not keep the agent record of run {run_id}: {error}"
                ));
            }
            return Ok(None);
        }
        let Json::Object(mut map_payload) = self.payload.clone() else {
            return Ok(None);
        };
        map_payload.remove(Hook::HOOK_HARNESS_SESSION);
        map_payload.insert("session_id".to_string(), json!(harness_session));
        Ok(Some(Hook {
            harness: self.harness,
            event: self.event.clone(),
            payload: Json::Object(map_payload),
        }))
    }

    /// Whether this is the prompt rook-link types to wake an idle agent for its run's time.
    fn is_wake(&self) -> bool {
        self.event == Hook::HOOK_PROMPT
            && Hook::text(&self.payload, "prompt").trim() == Hook::HOOK_WAKE_PROMPT
    }

    /// What an agent woke by rook is told as its turn starts: what the run's tick handed it, the
    /// program's warnings since first, or else that nothing is for it; nothing for any other hook.
    fn woken(&self, reply: Reply) -> String {
        if !self.is_wake() {
            return String::new();
        }
        let mut list_parts: Vec<String> = reply
            .list_warnings
            .iter()
            .map(|warning| format!("cookbook warning: {warning}"))
            .collect();
        list_parts.push(
            reply
                .text
                .unwrap_or_else(|| Hook::HOOK_WAKE_NOTHING.to_string()),
        );
        self.output(&Reply {
            context: Some(list_parts.join("\n\n")),
            ..Reply::default()
        })
    }

    /// As an agent ends a turn with nothing for it while its thread waits on the clock, wait in the
    /// hook for the time to come, and go on then, so a short sleep or timer costs the agent no turn.
    /// A time further off than the hook may wait ([`Hook::wait_budget`]) is handed to the agent to
    /// hold its turn for instead. The run's lock is let go while the hook waits, and the wait ends
    /// early when the run is stopped or its session drives another.
    ///
    /// # Errors
    ///
    /// A [`CliError`] when the run cannot be opened or kept again.
    fn wait_on_clock(
        &self,
        app: &App,
        run_id: &str,
        run: OpenRun,
        reply: Reply,
    ) -> Result<Reply, CliError> {
        if !matches!(
            self.event.as_str(),
            Hook::HOOK_STOP | Hook::HOOK_SUBAGENT_STOP
        ) {
            return Ok(reply);
        }
        let started = Instant::now();
        let budget = Hook::wait_budget();
        let mut run = run;
        let mut reply = reply;
        let mut list_warnings = std::mem::take(&mut reply.list_warnings);
        while reply.text.is_none() {
            let Some(due_ms) = run.machine.due_at(reply.thread) else {
                break;
            };
            let wait = Duration::from_millis(due_ms.saturating_sub(App::now_ms()));
            if started.elapsed() + wait > budget {
                let held = app.apply(
                    &mut run.machine,
                    Input::Hold {
                        job: reply.job.clone(),
                    },
                )?;
                run.commit()?;
                list_warnings.extend(held.list_warnings);
                reply.text = held.text;
                break;
            }
            let session_id = run.machine.state().session_id.clone();
            drop(run);
            if !app.wait_for_clock(run_id, session_id.as_deref(), due_ms) {
                reply.list_warnings = list_warnings;
                return Ok(reply);
            }
            run = app.store().open(run_id)?;
            let ticked = app.apply(
                &mut run.machine,
                Input::Tick {
                    job: reply.job.clone(),
                },
            )?;
            run.commit()?;
            list_warnings.extend(ticked.list_warnings);
            reply.text = ticked.text;
        }
        reply.list_warnings = list_warnings;
        Ok(reply)
    }

    /// How long a hook may wait on the clock in all: `RUNA_RT_HOOK_WAIT` seconds, else
    /// [`Hook::HOOK_WAIT_SECONDS`].
    fn wait_budget() -> Duration {
        let seconds = std::env::var(Hook::HOOK_WAIT_ENV)
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
            .unwrap_or(Hook::HOOK_WAIT_SECONDS);
        Duration::from_secs(seconds)
    }

    fn input(&self, state: &RunState, tokens: Option<u64>) -> Option<Input> {
        let input = match self.event.as_str() {
            Hook::HOOK_SESSION_START => Input::Context {
                is_session_start: true,
                prompt: None,
            },
            Hook::HOOK_PROMPT if self.is_wake() => Input::Tick { job: None },
            Hook::HOOK_PROMPT if self.is_agy_notice() => return None,
            Hook::HOOK_PROMPT => Input::Context {
                is_session_start: false,
                prompt: Some(Hook::text(&self.payload, "prompt")),
            },
            Hook::HOOK_TOOL_DONE => Input::Tool {
                tool_name: Hook::text(&self.payload, "tool_name"),
                tool_input: self
                    .payload
                    .get("tool_input")
                    .cloned()
                    .unwrap_or_else(|| json!({})),
                agent_id: Some(Hook::text(&self.payload, "agent_id")).filter(|id| !id.is_empty()),
            },
            Hook::HOOK_STOP => Input::TurnEnded {
                tokens: Hook::tokens(&self.payload).or(tokens),
            },
            Hook::HOOK_SUBAGENT_STOP => {
                let agent_id = Hook::text(&self.payload, "agent_id");
                if agent_id.is_empty() {
                    return None;
                }
                let is_attached = state
                    .map_jobs
                    .values()
                    .any(|job| job.agent_id.as_deref() == Some(agent_id.as_str()));
                let job = if is_attached {
                    None
                } else {
                    self.job_in_transcript()
                };
                Input::SubagentTurnEnded(SubagentTurn {
                    agent_id,
                    job,
                    last_message: Hook::text(&self.payload, "last_assistant_message"),
                })
            }
            _ => return None,
        };
        Some(input)
    }

    fn output(&self, reply: &Reply) -> String {
        let is_turn_start = matches!(
            self.event.as_str(),
            Hook::HOOK_SESSION_START | Hook::HOOK_PROMPT
        );
        if self.harness == Harness::Agy {
            return Hook::agy_output(is_turn_start, reply);
        }
        if is_turn_start {
            return match &reply.context {
                Some(context) => json!({
                    "hookSpecificOutput": {
                        "hookEventName": self.event,
                        "additionalContext": context,
                    }
                })
                .to_string(),
                None => String::new(),
            };
        }
        let mut map_output = serde_json::Map::new();
        if let Some(text) = &reply.text {
            map_output.insert("decision".to_string(), json!("block"));
            map_output.insert("reason".to_string(), json!(text));
        }
        if !reply.list_warnings.is_empty() {
            let warnings = reply
                .list_warnings
                .iter()
                .map(|warning| format!("cookbook warning: {warning}"))
                .collect::<Vec<String>>()
                .join("\n");
            map_output.insert("systemMessage".to_string(), json!(warnings));
        }
        if map_output.is_empty() {
            String::new()
        } else {
            Json::Object(map_output).to_string()
        }
    }

    /// What Antigravity is told: context as a system message added as the turn starts, and the
    /// next step as the reason to go on as the turn ends. Antigravity shows the user nothing a hook
    /// prints, so the program's warnings go with the step, and are not shown without one.
    fn agy_output(is_turn_start: bool, reply: &Reply) -> String {
        if is_turn_start {
            return match &reply.context {
                Some(context) => json!({
                    "injectSteps": [{"systemMessage": {"systemMessage": context}}]
                })
                .to_string(),
                None => String::new(),
            };
        }
        let Some(text) = &reply.text else {
            return String::new();
        };
        let list_warnings: Vec<String> = reply
            .list_warnings
            .iter()
            .map(|warning| format!("cookbook warning: {warning}"))
            .collect();
        let reason = if list_warnings.is_empty() {
            text.clone()
        } else {
            format!("{}\n\n{text}", list_warnings.join("\n"))
        };
        json!({"decision": "continue", "reason": reason}).to_string()
    }

    /// The tokens the agent's turn used, read from its transcript past where the run's last `Stop`
    /// left it. The run's first hook with a transcript only notes where it ends; any other hook than
    /// `Stop` reads nothing.
    fn turn_tokens(&self, app: &App, run_id: &str) -> Option<u64> {
        let transcript = Hook::text(&self.payload, "transcript_path");
        if transcript.is_empty() {
            return None;
        }
        let meter_path = app.store().run_dir(run_id).join(TokenMeter::METER_FILE);
        let transcript_path = std::path::Path::new(&transcript);
        let mut meter = TokenMeter::load(&meter_path, &transcript);
        let tokens = if meter.is_new() {
            meter.start_at_end(self.harness, transcript_path);
            None
        } else if self.event == Hook::HOOK_STOP {
            meter.read_on(self.harness, transcript_path)
        } else {
            return None;
        };
        if !meter.save(&meter_path) {
            app.log(&format!("could not keep the token meter of run {run_id}"));
        }
        tokens
    }

    /// Keep where the agent's transcript, working directory and config folder are, and a
    /// subagent's transcript, as this hook says, in the run's `agent.json`; a record that cannot be
    /// kept is logged, and the hook goes on.
    fn note_agent(&self, app: &App, run_id: &str) {
        let given =
            |key: &str| Some(Hook::text(&self.payload, key)).filter(|text| !text.is_empty());
        let harness = match self.harness {
            Harness::Claude => AgentHarness::Claude,
            Harness::Codex => AgentHarness::Codex,
            Harness::Agy => AgentHarness::Agy,
        };
        let mut record = AgentRecord {
            harness: Some(self.harness.name().to_string()),
            transcript: given("transcript_path"),
            cwd: given("cwd"),
            config_dir: harness
                .config_dir()
                .map(|dir| dir.to_string_lossy().into_owned()),
            ..AgentRecord::default()
        };
        if let (Some(agent_id), Some(transcript)) =
            (given("agent_id"), given("agent_transcript_path"))
        {
            record.map_subagents.insert(agent_id, transcript);
        }
        if let Err(error) = app.store().keep_agent_record(run_id, &record) {
            app.log(&format!(
                "could not keep the agent record of run {run_id}: {error}"
            ));
        }
    }

    /// The job a subagent runs, from the head of its transcript: for Codex, the name its task was
    /// given, the last part of the rollout's `agent_path`, as the subagent's message itself is kept
    /// encrypted; for the others, the job its prompt marks.
    fn job_in_transcript(&self) -> Option<String> {
        let path = Some(Hook::text(&self.payload, "agent_transcript_path"))
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| Hook::text(&self.payload, "transcript_path"));
        let head = Hook::head_of(&path)?;
        if self.harness == Harness::Codex {
            return Hook::codex_task_job(&head);
        }
        runa_rt_core::Machine::job_in_prompt(&head)
    }

    /// The job a Codex rollout's subagent was named for: the last part of the `agent_path` its
    /// first line, the session's meta, gives (`/root/j2`).
    fn codex_task_job(head: &str) -> Option<String> {
        let meta: Json = serde_json::from_str(head.lines().next()?).ok()?;
        let agent_path = meta["payload"]["agent_path"].as_str()?;
        let task = agent_path.rsplit('/').next()?;
        runa_rt_core::Machine::is_job_id(task).then(|| task.to_string())
    }

    /// An Antigravity hook from a subagent's own conversation, which drives no run, as a hook of
    /// the session that started it: Antigravity gives a subagent a conversation of its own and fires
    /// its hooks there, naming no parent, but the conversation's first step is the message the
    /// parent started it with (`[Message] … sender=<parent> …`). Its `Stop` reads as the parent's
    /// `SubagentStop` and its `PostToolUse` as a call from the subagent, both carrying the
    /// conversation as `agent_id`, its transcript as `agent_transcript_path` and, for `Stop`, its
    /// last answer as `last_assistant_message`; any other event is nothing to the run.
    ///
    /// # Returns
    ///
    /// The hook as the parent's, or `None` for one that is not a subagent's.
    fn agy_subagent(&self) -> Option<Hook> {
        if self.harness != Harness::Agy || self.payload.get("agent_id").is_some() {
            return None;
        }
        let event = match self.event.as_str() {
            Hook::HOOK_STOP => Hook::HOOK_SUBAGENT_STOP,
            Hook::HOOK_TOOL_DONE => Hook::HOOK_TOOL_DONE,
            _ => return None,
        };
        let transcript = Hook::text(&self.payload, "transcript_path");
        let parent = Hook::agy_sender(&Hook::head_of(&transcript)?)?;
        let Json::Object(mut map_payload) = self.payload.clone() else {
            return None;
        };
        let conversation = Hook::text(&self.payload, "session_id");
        map_payload.insert("session_id".to_string(), json!(parent));
        map_payload.insert("agent_id".to_string(), json!(conversation));
        map_payload.insert("agent_transcript_path".to_string(), json!(transcript));
        map_payload.remove("transcript_path");
        if event == Hook::HOOK_SUBAGENT_STOP {
            let answer = Hook::agy_steps(&transcript)
                .iter()
                .rev()
                .find(|step| step["type"] == Hook::HOOK_AGY_MODEL_STEP)
                .and_then(|step| step["content"].as_str())
                .unwrap_or_default()
                .to_string();
            map_payload.insert("last_assistant_message".to_string(), json!(answer));
        }
        Some(Hook {
            harness: Harness::Agy,
            event: event.to_string(),
            payload: Json::Object(map_payload),
        })
    }

    /// The agent that started an Antigravity conversation, from its transcript's first step: the
    /// `sender` of the message it begins with, when that is a conversation's id.
    fn agy_sender(head: &str) -> Option<String> {
        let step: Json = serde_json::from_str(head.lines().next()?).ok()?;
        let content = step["content"].as_str()?;
        let message = &content[content.find(Hook::HOOK_AGY_MESSAGE_MARK)?..];
        let after = &message
            [message.find(Hook::HOOK_AGY_SENDER_MARK)? + Hook::HOOK_AGY_SENDER_MARK.len()..];
        let sender: String = after
            .chars()
            .take_while(|character| character.is_ascii_hexdigit() || *character == '-')
            .collect();
        (sender.len() == Hook::HOOK_AGY_ID_CHARS).then_some(sender)
    }

    /// Whether an Antigravity turn starts with no prompt of the user's: a turn the conversation
    /// begins on its own, as when a subagent it started finishes, has no `USER_INPUT` step after
    /// its model's last answer. A transcript that cannot be read takes the turn for a prompt.
    fn is_agy_notice(&self) -> bool {
        if self.harness != Harness::Agy {
            return false;
        }
        let list_steps = Hook::agy_steps(&Hook::text(&self.payload, "transcript_path"));
        let last_of = |kind: &str| list_steps.iter().rposition(|step| step["type"] == kind);
        match (
            last_of(Hook::HOOK_AGY_USER_STEP),
            last_of(Hook::HOOK_AGY_MODEL_STEP),
        ) {
            (Some(prompt), Some(answer)) => answer > prompt,
            (None, Some(_)) => true,
            _ => false,
        }
    }

    /// The steps at the end of an Antigravity transcript, oldest first; none when it cannot be read.
    fn agy_steps(path: &str) -> Vec<Json> {
        let Ok(mut file) = std::fs::File::open(path) else {
            return Vec::new();
        };
        let length = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);
        let start = length.saturating_sub(Hook::HOOK_TRANSCRIPT_TAIL_BYTES);
        let mut bytes = Vec::new();
        if file.seek(SeekFrom::Start(start)).is_err() || file.read_to_end(&mut bytes).is_err() {
            return Vec::new();
        }
        String::from_utf8_lossy(&bytes)
            .lines()
            .skip(usize::from(start > 0))
            .filter_map(|line| serde_json::from_str::<Json>(line).ok())
            .collect()
    }

    /// The head of a transcript, as text; `None` when it cannot be read.
    fn head_of(path: &str) -> Option<String> {
        if path.is_empty() {
            return None;
        }
        let file = std::fs::File::open(path).ok()?;
        let mut bytes = Vec::new();
        file.take(Hook::HOOK_TRANSCRIPT_HEAD_BYTES)
            .read_to_end(&mut bytes)
            .ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn tokens(payload: &Json) -> Option<u64> {
        let usage = payload.get("usage")?;
        let input = usage.get("input_tokens").and_then(Json::as_u64);
        let output = usage.get("output_tokens").and_then(Json::as_u64);
        match (input, output) {
            (None, None) => None,
            _ => Some(input.unwrap_or(0) + output.unwrap_or(0)),
        }
    }

    fn text(payload: &Json, key: &str) -> String {
        payload
            .get(key)
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_string()
    }
}
