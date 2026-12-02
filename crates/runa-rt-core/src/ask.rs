use crate::agent::{AgentContext, AgentHarness, AgentRecord};
use crate::dataflow::FlowError;
use crate::shell::SystemShell;
use crate::state::RunState;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// A question for a copy of a run's agent, made from its session where the run stands, so the
/// agent itself and the run never see it: what the `agentAsk` request carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentAsk {
    /// The question.
    pub question: String,
    /// The copy an earlier question made, to go on asking; a new copy when `None`.
    pub fork: Option<String>,
    /// The job whose agent to ask; the session's own agent's for none.
    pub job: Option<String>,
}

/// What the copy answered, and how to ask it again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentAnswer {
    /// The copy's reply, as plain text.
    pub answer: String,
    /// The copy's session, to send back as `fork` for a follow-up question.
    pub fork: String,
    /// The harness the copy runs in: `claude`.
    pub harness: String,
}

/// Why a copy of the agent could not be asked.
#[derive(Debug, thiserror::Error)]
pub enum AskError {
    /// No question was given.
    #[error("ask the agent something: the question is empty")]
    NoQuestion,
    /// The run's hooks have not said where the agent's session is.
    #[error("{0}")]
    NoSession(String),
    /// The run has no such job.
    #[error("{0}")]
    Flow(#[from] FlowError),
    /// The agent runs in Codex.
    #[error("asking a copy of a Codex agent is not supported yet; tell the agent instead")]
    Codex,
    /// The agent runs in Antigravity.
    #[error("asking a copy of an Antigravity agent is not supported yet; tell the agent instead")]
    Agy,
    /// The agent runs in a harness runa-rt does not know, or none it has been told of.
    #[error("asking a copy of the agent needs Claude Code, and the run's agent runs in {harness}")]
    UnknownHarness {
        /// The harness named, or a phrase for none.
        harness: String,
    },
    /// The job is run by a subagent, whose session cannot be resumed on its own.
    #[error("asking a copy of job {job}'s subagent is not supported yet; ask the session's agent")]
    Subagent {
        /// The job.
        job: String,
    },
    /// No `claude` to run.
    #[error("claude is not on PATH, in ~/.local/bin or in ~/.claude/local")]
    NoClaude,
    /// `claude` could not be started.
    #[error("claude could not be started: {0}")]
    Spawn(#[source] std::io::Error),
    /// `claude` ran past the time it is given.
    #[error("the copy of the agent did not answer within {seconds} seconds")]
    TimedOut {
        /// The time given.
        seconds: u64,
    },
    /// `claude` exited with a failure, or said its turn failed.
    #[error("claude failed: {reason}")]
    Failed {
        /// Why, with the end of what it wrote to stderr.
        reason: String,
    },
}

impl AgentAsk {
    /// The environment variable the asker sets on the copy, which makes every rook hook the copy
    /// fires do nothing, so it cannot move the run or report itself as an agent of its own.
    pub const ASK_COPY_ENV: &'static str = "ROOK_AGENT_COPY";
    /// The longest the copy is given to answer.
    pub const ASK_TIMEOUT: Duration = Duration::from_secs(300);
    /// How much of what a failed `claude` wrote to stderr the failure carries, its last characters.
    pub const ASK_STDERR_TAIL_CHARS: usize = 2_000;
    /// The harness name a copy can be made in.
    pub const ASK_HARNESS: &'static str = "claude";
    /// The tools the copy may use: reading only.
    pub const ASK_ALLOWED_TOOLS: &'static str = "Read,Grep,Glob,LS";
    /// The tools the copy may not use: none that runs, changes or fetches anything.
    pub const ASK_DISALLOWED_TOOLS: &'static str =
        "Bash,Edit,Write,MultiEdit,NotebookEdit,WebFetch,WebSearch,Task";
    /// The prefixes of the variables that bind a process to a rook session, removed from the
    /// copy's environment.
    pub const ASK_SESSION_ENV_PREFIXES: [&'static str; 2] = ["RUNA_RT_", "ROOK_"];
    /// The tmux variables removed from the copy's environment.
    pub const ASK_TMUX_ENVS: [&'static str; 2] = ["TMUX", "TMUX_PANE"];
    /// The variable naming Claude Code's config folder.
    pub const ASK_CONFIG_ENV: &'static str = "CLAUDE_CONFIG_DIR";
    /// Where `claude` is looked for after PATH, under the home folder.
    pub const ASK_CLAUDE_FALLBACKS: [&'static str; 2] =
        [".local/bin/claude", ".claude/local/claude"];
    /// What the copy is told it is for, after its own system prompt.
    pub const ASK_SYSTEM_PROMPT: &'static str = "The author of the cookbook this session follows \
        is debugging the cookbook's run, which is paused, typically at a breakpoint. You are a copy \
        of the session, made at this point only to answer the author's questions; the session \
        itself goes on without you. Answer from what you know at this point, and say plainly what \
        you do not know or were never told. Do not carry on with the cookbook, run commands or \
        change files.";
    const ASK_POLL: Duration = Duration::from_millis(50);

    /// Ask a copy of the run's agent the question.
    ///
    /// # Arguments
    ///
    /// * `state` - the run's state, for the job's subagent, the harness and the model
    /// * `record` - where the run's hooks said the agent keeps its session; `None` when they have
    ///   said nothing yet
    ///
    /// # Returns
    ///
    /// The copy's answer and its session.
    ///
    /// # Errors
    ///
    /// An [`AskError`] when there is no question, no session to copy, the agent does not run in
    /// Claude Code, or `claude` cannot be run, fails or runs past [`AgentAsk::ASK_TIMEOUT`].
    pub fn ask(
        &self,
        state: &RunState,
        record: Option<&AgentRecord>,
    ) -> Result<AgentAnswer, AskError> {
        if self.question.trim().is_empty() {
            return Err(AskError::NoQuestion);
        }
        let empty = AgentRecord::default();
        let record = record.unwrap_or(&empty);
        let harness_name = record.harness.clone().or_else(|| state.harness.clone());
        match harness_name.as_deref().and_then(AgentHarness::named) {
            Some(AgentHarness::Claude) => {}
            Some(AgentHarness::Codex) => return Err(AskError::Codex),
            Some(AgentHarness::Agy) => return Err(AskError::Agy),
            None => {
                return Err(AskError::UnknownHarness {
                    harness: harness_name.unwrap_or_else(|| "no harness it has named".to_string()),
                });
            }
        }
        let session = match &self.fork {
            Some(fork) => fork.clone(),
            None => self.session_of(state, record)?,
        };
        let model = if self.job.is_none() {
            state.model.clone()
        } else {
            None
        };
        let cwd = record.cwd.clone().unwrap_or_else(|| state.project.clone());
        let mut command = Command::new(AgentAsk::claude_path()?);
        command.args(self.arguments(&session, model.as_deref()));
        command.current_dir(&cwd);
        AgentAsk::isolate(&mut command, record.config_dir.as_deref());
        let output = AgentAsk::run(command)?;
        AgentAsk::answer_of(
            output.status.success(),
            &String::from_utf8_lossy(&output.stdout),
            &String::from_utf8_lossy(&output.stderr),
        )
    }

    /// The `claude` command line's arguments, the question last after `--`.
    ///
    /// # Arguments
    ///
    /// * `session` - the session to resume: the agent's, forked; or the copy's, as it is
    /// * `model` - the agent's model, when the run knows it
    pub fn arguments(&self, session: &str, model: Option<&str>) -> Vec<String> {
        let mut list_arguments = vec![
            "-p".to_string(),
            "--resume".to_string(),
            session.to_string(),
        ];
        if self.fork.is_none() {
            list_arguments.push("--fork-session".to_string());
        }
        list_arguments.extend(
            [
                "--output-format",
                "json",
                "--allowedTools",
                AgentAsk::ASK_ALLOWED_TOOLS,
                "--disallowedTools",
                AgentAsk::ASK_DISALLOWED_TOOLS,
                "--append-system-prompt",
                AgentAsk::ASK_SYSTEM_PROMPT,
            ]
            .map(str::to_string),
        );
        if let Some(model) = model.filter(|model| !model.is_empty()) {
            list_arguments.push("--model".to_string());
            list_arguments.push(model.to_string());
        }
        list_arguments.push("--".to_string());
        list_arguments.push(self.question.clone());
        list_arguments
    }

    /// The agent's session to copy: its transcript's stem. A job a subagent runs is refused.
    fn session_of(&self, state: &RunState, record: &AgentRecord) -> Result<String, AskError> {
        let transcript = AgentContext::transcript_of(state, record, self.job.as_deref())?
            .map_err(AskError::NoSession)?;
        if let Some(job) = &self.job
            && record.transcript.as_deref() != Some(transcript.as_str())
        {
            return Err(AskError::Subagent { job: job.clone() });
        }
        Path::new(&transcript)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .filter(|stem| !stem.is_empty())
            .ok_or_else(|| {
                AskError::NoSession(format!("the transcript {transcript} names no session"))
            })
    }

    /// `claude` on PATH, else in the home folder's usual places.
    fn claude_path() -> Result<PathBuf, AskError> {
        let on_path = std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).collect::<Vec<PathBuf>>())
            .unwrap_or_default()
            .into_iter()
            .map(|dir| dir.join(AgentAsk::ASK_HARNESS));
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let fallbacks = AgentAsk::ASK_CLAUDE_FALLBACKS
            .iter()
            .filter_map(|fallback| home.as_ref().map(|home| home.join(fallback)));
        on_path
            .chain(fallbacks)
            .find(|path| path.is_file())
            .ok_or(AskError::NoClaude)
    }

    /// Take away what binds the copy to the run's session and pane, mark it a copy, and point it
    /// at the agent's config folder.
    fn isolate(command: &mut Command, config_dir: Option<&str>) {
        let list_bound: Vec<OsString> = std::env::vars_os()
            .map(|(name, _)| name)
            .filter(|name| {
                let name = name.to_string_lossy();
                AgentAsk::ASK_SESSION_ENV_PREFIXES
                    .iter()
                    .any(|prefix| name.starts_with(prefix))
                    || AgentAsk::ASK_TMUX_ENVS.contains(&name.as_ref())
            })
            .collect();
        for name in list_bound {
            command.env_remove(name);
        }
        command.env(AgentAsk::ASK_COPY_ENV, "1");
        let default_dir = std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude"));
        match config_dir.filter(|dir| !dir.is_empty()) {
            Some(dir) if default_dir.as_deref() != Some(Path::new(dir)) => {
                command.env(AgentAsk::ASK_CONFIG_ENV, dir);
            }
            _ => {
                command.env_remove(AgentAsk::ASK_CONFIG_ENV);
            }
        }
    }

    /// Run `claude` to its end or the time limit.
    ///
    /// # Returns
    ///
    /// How it exited, and what it wrote to stdout and stderr.
    fn run(mut command: Command) -> Result<Output, AskError> {
        let started = Instant::now();
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(AskError::Spawn)?;
        let stdout = SystemShell::reader(child.stdout.take());
        let stderr = SystemShell::reader(child.stderr.take());
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if started.elapsed() >= AgentAsk::ASK_TIMEOUT => {
                    // A child that will not die is left; the ask has failed either way.
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(AskError::TimedOut {
                        seconds: AgentAsk::ASK_TIMEOUT.as_secs(),
                    });
                }
                Ok(None) => std::thread::sleep(AgentAsk::ASK_POLL),
                Err(error) => return Err(AskError::Spawn(error)),
            }
        };
        Ok(Output {
            status,
            stdout: stdout.join().unwrap_or_default().into_bytes(),
            stderr: stderr.join().unwrap_or_default().into_bytes(),
        })
    }

    /// The answer in `claude`'s JSON result, or why there is none.
    fn answer_of(is_success: bool, stdout: &str, stderr: &str) -> Result<AgentAnswer, AskError> {
        let tail = |text: &str| {
            let text = text.trim();
            let count = text.chars().count();
            text.chars()
                .skip(count.saturating_sub(AgentAsk::ASK_STDERR_TAIL_CHARS))
                .collect::<String>()
        };
        let result: Option<Json> = serde_json::from_str(stdout.trim()).ok();
        let field = |name: &str| {
            result
                .as_ref()
                .and_then(|result| result.get(name))
                .and_then(Json::as_str)
                .map(str::to_string)
        };
        let is_error = result
            .as_ref()
            .and_then(|result| result.get("is_error"))
            .and_then(Json::as_bool)
            .unwrap_or(false);
        if !is_success || is_error {
            let said = field("result")
                .or_else(|| field("subtype"))
                .filter(|said| !said.is_empty());
            let reason = match (said, tail(stderr)) {
                (Some(said), stderr) if stderr.is_empty() => said,
                (Some(said), stderr) => format!("{said}\n{stderr}"),
                (None, stderr) if !stderr.is_empty() => stderr,
                (None, _) => "it exited without saying why".to_string(),
            };
            return Err(AskError::Failed { reason });
        }
        match (field("result"), field("session_id")) {
            (Some(answer), Some(fork)) if !fork.is_empty() => Ok(AgentAnswer {
                answer,
                fork,
                harness: AgentAsk::ASK_HARNESS.to_string(),
            }),
            _ => Err(AskError::Failed {
                reason: format!(
                    "its output is not a result with a session: {}",
                    tail(stdout)
                ),
            }),
        }
    }
}
