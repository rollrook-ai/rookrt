use crate::app::{App, CliError};
use crate::cli::Harness;
use crate::tokens::TokenMeter;
use runa_rt_core::{
    AgentAsk, AgentHarness, AgentRecord, Input, OpenRun, Reply, RunState, SubagentTurn,
};
use serde_json::{Value as Json, json};
use std::io::Read;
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
    /// How much of a subagent's transcript is read for the job its prompt names.
    pub const HOOK_TRANSCRIPT_HEAD_BYTES: u64 = 64 * 1024;

    /// A hook from its payload, the event given or else the payload's own.
    pub fn new(harness: Harness, event: Option<String>, payload: Json) -> Hook {
        let event = event.unwrap_or_else(|| Hook::text(&payload, "hook_event_name"));
        Hook {
            harness,
            event,
            payload,
        }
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
            return Ok(String::new());
        };
        app.note_pane(&session_id);
        let mut run = app.store().open(&run_id)?;
        self.note_agent(app, &run_id);
        let tokens = self.turn_tokens(app, &run_id);
        let Some(input) = self.input(run.machine.state(), tokens) else {
            return Ok(String::new());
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
        Ok(self.output(&reply))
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
            Hook::HOOK_SUBAGENT_STOP if self.harness == Harness::Claude => {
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

    fn job_in_transcript(&self) -> Option<String> {
        let path = Some(Hook::text(&self.payload, "agent_transcript_path"))
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| Hook::text(&self.payload, "transcript_path"));
        let file = std::fs::File::open(path).ok()?;
        let mut bytes = Vec::new();
        file.take(Hook::HOOK_TRANSCRIPT_HEAD_BYTES)
            .read_to_end(&mut bytes)
            .ok()?;
        runa_rt_core::Machine::job_in_prompt(&String::from_utf8_lossy(&bytes))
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
