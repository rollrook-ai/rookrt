use crate::agent::{AgentContext, AgentHarness, AgentRecord};
use crate::dataflow::FlowError;
use crate::shell::SystemShell;
use crate::state::RunState;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::ffi::OsString;
use std::io::Read;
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
    /// The harness the copy runs in: `claude`, `codex` or `agy`.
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
    /// The agent runs in a harness runa-rt does not know, or none it has been told of.
    #[error(
        "asking a copy of the agent needs Claude Code, Codex or Antigravity, and the run's agent runs in {harness}"
    )]
    UnknownHarness {
        /// The harness named, or a phrase for none.
        harness: String,
    },
    /// The job is run by a Claude Code subagent, whose session cannot be resumed on its own.
    #[error("asking a copy of job {job}'s subagent is not supported yet; ask the session's agent")]
    Subagent {
        /// The job.
        job: String,
    },
    /// A program the copy needs is not found.
    #[error("{program} is not on PATH or in {places}")]
    NoProgram {
        /// The program.
        program: String,
        /// Where else it was looked for.
        places: String,
    },
    /// A program could not be started.
    #[error("{program} could not be started: {source}")]
    Spawn {
        /// The program.
        program: String,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// The copy ran past the time it is given.
    #[error("the copy of the agent did not answer within {seconds} seconds")]
    TimedOut {
        /// The time given.
        seconds: u64,
    },
    /// The harness exited with a failure, or said its turn failed.
    #[error("{program} failed: {reason}")]
    Failed {
        /// The program.
        program: String,
        /// Why, with the end of what it wrote to stderr.
        reason: String,
    },
    /// An Antigravity conversation could not be copied.
    #[error("the Antigravity conversation {conversation} could not be copied: {reason}")]
    Copy {
        /// The conversation.
        conversation: String,
        /// Why.
        reason: String,
    },
}

impl AgentAsk {
    /// The environment variable the asker sets on the copy, which makes every rook hook the copy
    /// fires do nothing, so it cannot move the run or report itself as an agent of its own.
    pub const ASK_COPY_ENV: &'static str = "ROOK_AGENT_COPY";
    /// The longest the copy is given to answer.
    pub const ASK_TIMEOUT: Duration = Duration::from_secs(300);
    /// How much of what a failed harness wrote to stderr the failure carries, its last characters.
    pub const ASK_STDERR_TAIL_CHARS: usize = 2_000;
    /// The tools a Claude Code copy may use: reading only.
    pub const ASK_ALLOWED_TOOLS: &'static str = "Read,Grep,Glob,LS";
    /// The tools a Claude Code copy may not use: none that runs, changes or fetches anything.
    pub const ASK_DISALLOWED_TOOLS: &'static str =
        "Bash,Edit,Write,MultiEdit,NotebookEdit,WebFetch,WebSearch,Task";
    /// The prefixes of the variables that bind a process to a rook session, removed from the
    /// copy's environment.
    pub const ASK_SESSION_ENV_PREFIXES: [&'static str; 2] = ["RUNA_RT_", "ROOK_"];
    /// The tmux variables removed from the copy's environment.
    pub const ASK_TMUX_ENVS: [&'static str; 2] = ["TMUX", "TMUX_PANE"];
    /// Where `claude` is looked for after PATH, under the home folder.
    pub const ASK_CLAUDE_FALLBACKS: [&'static str; 2] =
        [".local/bin/claude", ".claude/local/claude"];
    /// Where `codex` and `agy` are looked for after PATH, under the home folder.
    pub const ASK_LOCAL_BIN: &'static str = ".local/bin";
    /// What the copy is told it is for: after Claude Code's own system prompt, and before the first
    /// question to a Codex or Antigravity copy, which take no system prompt from the command line.
    pub const ASK_SYSTEM_PROMPT: &'static str = "The author of the cookbook this session follows \
        is debugging the cookbook's run, which is paused, typically at a breakpoint. You are a copy \
        of the session, made at this point only to answer the author's questions; the session \
        itself goes on without you. Answer from what you know at this point, and say plainly what \
        you do not know or were never told. Do not carry on with the cookbook, run commands or \
        change files.";
    /// What comes between the system prompt and the first question to a Codex or Antigravity copy.
    pub const ASK_QUESTION_LEAD: &'static str = "\n\nThe author asks:\n\n";
    /// The configuration a Codex copy runs with: a read-only sandbox that never asks for approval.
    pub const ASK_CODEX_CONFIG: [&'static str; 2] =
        ["sandbox_mode=\"read-only\"", "approval_policy=\"never\""];
    /// The JSON line Codex begins a thread with, and the one it reports an answer in.
    const ASK_CODEX_THREAD_STARTED: &'static str = "thread.started";
    const ASK_CODEX_ITEM_DONE: &'static str = "item.completed";
    const ASK_CODEX_MESSAGE: &'static str = "agent_message";
    const ASK_CODEX_TURN_FAILED: &'static str = "turn.failed";
    const ASK_CODEX_ERROR: &'static str = "error";
    /// The settings an Antigravity copy runs with, for that session only: every tool but reading
    /// needs a review, which a run with no one to ask denies, and no mode that approves edits.
    pub const ASK_AGY_SETTINGS: &'static str =
        r#"{"toolPermission":"request-review","agentMode":"","allowNonWorkspaceAccess":false}"#;
    /// Where Antigravity keeps each conversation, under its data folder, as `<id>.db`.
    pub const ASK_AGY_CONVERSATIONS: &'static str = "conversations";
    /// What Antigravity's result says of a turn that succeeded.
    const ASK_AGY_SUCCESS: &'static str = "SUCCESS";
    /// The query naming a conversation's trajectories, each kept under an id of its own.
    const ASK_AGY_TRAJECTORIES: &'static str = "SELECT trajectory_id FROM trajectory_meta";
    /// The checks a copied conversation must pass, its indexes rebuilt first.
    const ASK_AGY_CHECK: &'static str = "REINDEX; PRAGMA integrity_check;";
    /// What `PRAGMA integrity_check` prints for a sound database.
    const ASK_AGY_CHECK_OK: &'static str = "ok";
    /// The length of an id Antigravity and Codex give a session, a UUID as text.
    const ASK_ID_CHARS: usize = 36;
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
    /// An [`AskError`] when there is no question, no session to copy, the agent runs in no harness
    /// runa-rt knows, or the harness cannot be run, fails or runs past [`AgentAsk::ASK_TIMEOUT`].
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
        let Some(harness) = harness_name.as_deref().and_then(AgentHarness::named) else {
            return Err(AskError::UnknownHarness {
                harness: harness_name.unwrap_or_else(|| "no harness it has named".to_string()),
            });
        };
        let session = match &self.fork {
            Some(fork) => fork.clone(),
            None => self.session_of(harness, state, record)?,
        };
        let cwd = record.cwd.clone().unwrap_or_else(|| state.project.clone());
        match harness {
            AgentHarness::Claude => {
                let model = if self.job.is_none() {
                    state.model.clone()
                } else {
                    None
                };
                let mut command = Command::new(AgentAsk::program_path(
                    "claude",
                    &AgentAsk::ASK_CLAUDE_FALLBACKS,
                )?);
                command.args(self.arguments(&session, model.as_deref()));
                command.current_dir(&cwd);
                AgentAsk::isolate(&mut command, harness, record.config_dir.as_deref());
                let output = AgentAsk::run("claude", command)?;
                AgentAsk::answer_of(
                    output.status.success(),
                    &String::from_utf8_lossy(&output.stdout),
                    &String::from_utf8_lossy(&output.stderr),
                )
            }
            AgentHarness::Codex => {
                let mut command = Command::new(AgentAsk::program_path(
                    "codex",
                    &[AgentAsk::local_bin("codex").as_str()],
                )?);
                command.args(self.codex_arguments(&session));
                command.current_dir(&cwd);
                AgentAsk::isolate(&mut command, harness, record.config_dir.as_deref());
                let output = AgentAsk::run("codex", command)?;
                AgentAsk::codex_answer_of(
                    output.status.success(),
                    &String::from_utf8_lossy(&output.stdout),
                    &String::from_utf8_lossy(&output.stderr),
                )
            }
            AgentHarness::Agy => {
                let conversation = match &self.fork {
                    Some(fork) => fork.clone(),
                    None => AgentAsk::copy_agy(&AgentAsk::agy_data_dir(record), &session)?,
                };
                let mut command = Command::new(AgentAsk::program_path(
                    "agy",
                    &[AgentAsk::local_bin("agy").as_str()],
                )?);
                command.args(self.agy_arguments(&conversation));
                command.current_dir(&cwd);
                AgentAsk::isolate(&mut command, harness, None);
                let output = AgentAsk::run("agy", command)?;
                AgentAsk::agy_answer_of(
                    output.status.success(),
                    &conversation,
                    &String::from_utf8_lossy(&output.stdout),
                    &String::from_utf8_lossy(&output.stderr),
                )
            }
        }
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

    /// The `codex` command line's arguments: `exec fork` of the agent's session for the first
    /// question, which copies it under a new id and leaves it as it was, and `exec resume` of the
    /// copy for a follow-up; read-only, never asking for approval, with no hooks, the question last
    /// after `--`.
    ///
    /// # Arguments
    ///
    /// * `session` - the session to fork: the agent's; or the copy's, to resume
    pub fn codex_arguments(&self, session: &str) -> Vec<String> {
        let verb = if self.fork.is_none() {
            "fork"
        } else {
            "resume"
        };
        let mut list_arguments: Vec<String> = ["exec", verb, session, "--json"]
            .iter()
            .chain(&["--skip-git-repo-check", "--disable", "hooks"])
            .map(|argument| argument.to_string())
            .collect();
        for config in AgentAsk::ASK_CODEX_CONFIG {
            list_arguments.push("-c".to_string());
            list_arguments.push(config.to_string());
        }
        list_arguments.push("--".to_string());
        list_arguments.push(self.prompt());
        list_arguments
    }

    /// The `agy` command line's arguments: the conversation to go on, which is always a copy, the
    /// session's settings that leave the copy reading only, and the question as `--print`'s value,
    /// so one that starts with a dash is read as text.
    ///
    /// # Arguments
    ///
    /// * `conversation` - the copy's conversation
    pub fn agy_arguments(&self, conversation: &str) -> Vec<String> {
        vec![
            "--conversation".to_string(),
            conversation.to_string(),
            "--output-format".to_string(),
            "json".to_string(),
            "--settings".to_string(),
            AgentAsk::ASK_AGY_SETTINGS.to_string(),
            format!("--print={}", self.prompt()),
        ]
    }

    /// What a Codex or Antigravity copy is sent: the first question after what the copy is for, a
    /// follow-up as it is.
    fn prompt(&self) -> String {
        if self.fork.is_some() {
            return self.question.clone();
        }
        format!(
            "{}{}{}",
            AgentAsk::ASK_SYSTEM_PROMPT,
            AgentAsk::ASK_QUESTION_LEAD,
            self.question
        )
    }

    /// The agent's session to copy, from its transcript: Claude Code's is the file's stem, Codex's
    /// the UUID its rollout's name ends with, Antigravity's the conversation folder the transcript
    /// sits in. A job a Claude Code subagent runs is refused; a Codex or Antigravity subagent's is
    /// a session of its own, and is copied as the agent's is.
    fn session_of(
        &self,
        harness: AgentHarness,
        state: &RunState,
        record: &AgentRecord,
    ) -> Result<String, AskError> {
        let transcript = AgentContext::transcript_of(state, record, self.job.as_deref())?
            .map_err(AskError::NoSession)?;
        if let Some(job) = &self.job
            && harness == AgentHarness::Claude
            && record.transcript.as_deref() != Some(transcript.as_str())
        {
            return Err(AskError::Subagent { job: job.clone() });
        }
        AgentAsk::session_in(harness, Path::new(&transcript)).ok_or_else(|| {
            AskError::NoSession(format!("the transcript {transcript} names no session"))
        })
    }

    /// The session a transcript is of, by its path.
    ///
    /// # Returns
    ///
    /// The session's id, or `None` when the path names none.
    pub fn session_in(harness: AgentHarness, transcript: &Path) -> Option<String> {
        let is_id = |text: &str| {
            text.len() == AgentAsk::ASK_ID_CHARS
                && text
                    .chars()
                    .all(|character| character.is_ascii_hexdigit() || character == '-')
        };
        let session = match harness {
            AgentHarness::Claude => transcript.file_stem()?.to_string_lossy().into_owned(),
            AgentHarness::Codex => {
                let stem = transcript.file_stem()?.to_string_lossy().into_owned();
                let start = stem.len().checked_sub(AgentAsk::ASK_ID_CHARS)?;
                stem.get(start..).filter(|id| is_id(id))?.to_string()
            }
            AgentHarness::Agy => transcript
                .ancestors()
                .filter_map(Path::file_name)
                .map(|name| name.to_string_lossy().into_owned())
                .find(|name| is_id(name))?,
        };
        Some(session).filter(|session| !session.is_empty())
    }

    /// Antigravity's data folder: the record's, else the one under the home folder.
    fn agy_data_dir(record: &AgentRecord) -> PathBuf {
        record
            .config_dir
            .as_deref()
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .or_else(|| AgentHarness::Agy.config_dir())
            .unwrap_or_default()
    }

    /// Copy an Antigravity conversation under a new id, leaving it as it was: a consistent copy of
    /// its database made by `sqlite3`'s `.backup` from a read-only connection, the conversation's
    /// id and each of its trajectories' ids written over with new ones of the same length, its
    /// indexes rebuilt and its integrity checked, and only then put where Antigravity finds it.
    /// Antigravity has no command that forks a conversation outside its terminal interface.
    ///
    /// # Arguments
    ///
    /// * `data_dir` - Antigravity's data folder
    /// * `conversation` - the conversation to copy
    ///
    /// # Returns
    ///
    /// The copy's id.
    ///
    /// # Errors
    ///
    /// [`AskError::Copy`] when the conversation is not there or the copy fails a step, and
    /// [`AskError::NoProgram`] when `sqlite3` is not found.
    pub fn copy_agy(data_dir: &Path, conversation: &str) -> Result<String, AskError> {
        let failed = |reason: String| AskError::Copy {
            conversation: conversation.to_string(),
            reason,
        };
        let folder = data_dir.join(AgentAsk::ASK_AGY_CONVERSATIONS);
        let source = folder.join(format!("{conversation}.db"));
        if !source.is_file() {
            return Err(failed(format!("{} is not there", source.display())));
        }
        let sqlite = AgentAsk::program_path("sqlite3", &[])?;
        let copy_id = AgentAsk::new_id().map_err(|error| failed(error.to_string()))?;
        let staged = folder.join(format!(".{copy_id}.db.copying"));
        let staged_text = staged.to_string_lossy().into_owned();
        if staged_text.contains('\'') {
            return Err(failed(format!("{staged_text} has a quote in it")));
        }
        let result = (|| {
            AgentAsk::sqlite(
                &sqlite,
                &[
                    "-readonly",
                    &source.to_string_lossy(),
                    &format!(".backup '{staged_text}'"),
                ],
            )
            .map_err(&failed)?;
            let list_trajectories: Vec<String> = AgentAsk::sqlite(
                &sqlite,
                &["-readonly", &staged_text, AgentAsk::ASK_AGY_TRAJECTORIES],
            )
            .map_err(&failed)?
            .lines()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .collect();
            let mut bytes = std::fs::read(&staged).map_err(|error| failed(error.to_string()))?;
            AgentAsk::write_over(&mut bytes, conversation, &copy_id).map_err(&failed)?;
            for trajectory in &list_trajectories {
                let new_trajectory =
                    AgentAsk::new_id().map_err(|error| failed(error.to_string()))?;
                AgentAsk::write_over(&mut bytes, trajectory, &new_trajectory).map_err(&failed)?;
            }
            std::fs::write(&staged, &bytes).map_err(|error| failed(error.to_string()))?;
            let checked = AgentAsk::sqlite(&sqlite, &[&staged_text, AgentAsk::ASK_AGY_CHECK])
                .map_err(&failed)?;
            if checked.trim() != AgentAsk::ASK_AGY_CHECK_OK {
                return Err(failed(format!("the copy is not sound: {}", checked.trim())));
            }
            std::fs::rename(&staged, folder.join(format!("{copy_id}.db")))
                .map_err(|error| failed(error.to_string()))
        })();
        if result.is_err() {
            for suffix in ["", "-wal", "-shm"] {
                // A staged copy left behind is only clutter; the ask has failed either way.
                let _ = std::fs::remove_file(format!("{staged_text}{suffix}"));
            }
        }
        result.map(|()| copy_id)
    }

    /// Write a text over each of its places in the bytes with another of the same length, which
    /// keeps every record that holds it the length it was.
    fn write_over(bytes: &mut [u8], from: &str, to: &str) -> Result<(), String> {
        if from.len() != to.len() || from.is_empty() {
            return Err(format!("{from} cannot be written over with {to}"));
        }
        let (from, to) = (from.as_bytes(), to.as_bytes());
        let mut start = 0;
        while let Some(offset) = bytes[start..]
            .windows(from.len())
            .position(|window| window == from)
        {
            let at = start + offset;
            bytes[at..at + to.len()].copy_from_slice(to);
            start = at + to.len();
        }
        Ok(())
    }

    /// Run `sqlite3` with its arguments to its end.
    ///
    /// # Returns
    ///
    /// What it printed, or why it failed.
    fn sqlite(sqlite: &Path, list_arguments: &[&str]) -> Result<String, String> {
        let output = Command::new(sqlite)
            .args(list_arguments)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| format!("sqlite3 could not be started: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "sqlite3 failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// A new random UUID, as text.
    fn new_id() -> std::io::Result<String> {
        let mut bytes = [0u8; 16];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(format!(
            "{}-{}-{}-{}-{}",
            &hex[0..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..32]
        ))
    }

    /// A program under `~/.local/bin`, as a path below the home folder.
    fn local_bin(program: &str) -> String {
        format!("{}/{program}", AgentAsk::ASK_LOCAL_BIN)
    }

    /// A program on PATH, else in the home folder's usual places.
    fn program_path(program: &str, list_fallbacks: &[&str]) -> Result<PathBuf, AskError> {
        let on_path = std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).collect::<Vec<PathBuf>>())
            .unwrap_or_default()
            .into_iter()
            .map(|dir| dir.join(program));
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let fallbacks = list_fallbacks
            .iter()
            .filter_map(|fallback| home.as_ref().map(|home| home.join(fallback)));
        on_path
            .chain(fallbacks)
            .find(|path| path.is_file())
            .ok_or_else(|| AskError::NoProgram {
                program: program.to_string(),
                places: if list_fallbacks.is_empty() {
                    "no other place".to_string()
                } else {
                    list_fallbacks
                        .iter()
                        .map(|fallback| format!("~/{fallback}"))
                        .collect::<Vec<String>>()
                        .join(", ")
                },
            })
    }

    /// Take away what binds the copy to the run's session and pane, mark it a copy, and point it
    /// at the agent's config folder: `CLAUDE_CONFIG_DIR` or `CODEX_HOME` set to the record's when
    /// that is not the default one under the home folder, and unset when it is.
    fn isolate(command: &mut Command, harness: AgentHarness, config_dir: Option<&str>) {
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
        let (variable, folder) = match harness {
            AgentHarness::Claude => ("CLAUDE_CONFIG_DIR", ".claude"),
            AgentHarness::Codex => ("CODEX_HOME", ".codex"),
            AgentHarness::Agy => return,
        };
        let default_dir = std::env::var_os("HOME").map(|home| PathBuf::from(home).join(folder));
        match config_dir.filter(|dir| !dir.is_empty()) {
            Some(dir) if default_dir.as_deref() != Some(Path::new(dir)) => {
                command.env(variable, dir);
            }
            _ => {
                command.env_remove(variable);
            }
        }
    }

    /// Run a harness to its end or the time limit.
    ///
    /// # Returns
    ///
    /// How it exited, and what it wrote to stdout and stderr.
    fn run(program: &str, mut command: Command) -> Result<Output, AskError> {
        let started = Instant::now();
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|source| AskError::Spawn {
                program: program.to_string(),
                source,
            })?;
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
                Err(source) => {
                    return Err(AskError::Spawn {
                        program: program.to_string(),
                        source,
                    });
                }
            }
        };
        Ok(Output {
            status,
            stdout: stdout.join().unwrap_or_default().into_bytes(),
            stderr: stderr.join().unwrap_or_default().into_bytes(),
        })
    }

    /// The last characters of what a program wrote, trimmed.
    fn tail(text: &str) -> String {
        let text = text.trim();
        let count = text.chars().count();
        text.chars()
            .skip(count.saturating_sub(AgentAsk::ASK_STDERR_TAIL_CHARS))
            .collect()
    }

    /// Why a harness failed: what it said, then the end of its stderr.
    fn reason(said: Option<String>, stderr: &str) -> String {
        match (said.filter(|said| !said.is_empty()), AgentAsk::tail(stderr)) {
            (Some(said), stderr) if stderr.is_empty() => said,
            (Some(said), stderr) => format!("{said}\n{stderr}"),
            (None, stderr) if !stderr.is_empty() => stderr,
            (None, _) => "it exited without saying why".to_string(),
        }
    }

    /// The answer in `claude`'s JSON result, or why there is none.
    fn answer_of(is_success: bool, stdout: &str, stderr: &str) -> Result<AgentAnswer, AskError> {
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
        let failed = |reason: String| AskError::Failed {
            program: "claude".to_string(),
            reason,
        };
        if !is_success || is_error {
            let said = field("result").or_else(|| field("subtype"));
            return Err(failed(AgentAsk::reason(said, stderr)));
        }
        match (field("result"), field("session_id")) {
            (Some(answer), Some(fork)) if !fork.is_empty() => Ok(AgentAnswer {
                answer,
                fork,
                harness: "claude".to_string(),
            }),
            _ => Err(failed(format!(
                "its output is not a result with a session: {}",
                AgentAsk::tail(stdout)
            ))),
        }
    }

    /// The answer in `codex exec --json`'s events: the thread it started, which is the copy, and
    /// its last message; or why there is none, from a failed turn or a stream error.
    fn codex_answer_of(
        is_success: bool,
        stdout: &str,
        stderr: &str,
    ) -> Result<AgentAnswer, AskError> {
        let mut fork = None;
        let mut answer = None;
        let mut failure = None;
        for event in stdout
            .lines()
            .filter_map(|line| serde_json::from_str::<Json>(line).ok())
        {
            match event["type"].as_str().unwrap_or_default() {
                AgentAsk::ASK_CODEX_THREAD_STARTED => {
                    fork = event["thread_id"].as_str().map(str::to_string);
                }
                AgentAsk::ASK_CODEX_ITEM_DONE
                    if event["item"]["type"] == AgentAsk::ASK_CODEX_MESSAGE =>
                {
                    answer = event["item"]["text"].as_str().map(str::to_string);
                }
                AgentAsk::ASK_CODEX_TURN_FAILED => {
                    failure = event["error"]["message"].as_str().map(str::to_string);
                }
                AgentAsk::ASK_CODEX_ERROR => {
                    failure = event["message"].as_str().map(str::to_string);
                }
                _ => {}
            }
        }
        let failed = |reason: String| AskError::Failed {
            program: "codex".to_string(),
            reason,
        };
        if !is_success || failure.is_some() {
            return Err(failed(AgentAsk::reason(failure, stderr)));
        }
        match (answer, fork) {
            (Some(answer), Some(fork)) if !fork.is_empty() => Ok(AgentAnswer {
                answer,
                fork,
                harness: "codex".to_string(),
            }),
            _ => Err(failed(format!(
                "its output has no answer in a thread: {}",
                AgentAsk::tail(stdout)
            ))),
        }
    }

    /// The answer in `agy --output-format json`'s result, the copy being the conversation it went
    /// on; or why there is none.
    fn agy_answer_of(
        is_success: bool,
        conversation: &str,
        stdout: &str,
        stderr: &str,
    ) -> Result<AgentAnswer, AskError> {
        let result: Json = serde_json::from_str(stdout.trim()).unwrap_or_else(|_| json!({}));
        let field = |name: &str| result[name].as_str().map(str::to_string);
        let failed = |reason: String| AskError::Failed {
            program: "agy".to_string(),
            reason,
        };
        let is_succeeded = field("status").as_deref() == Some(AgentAsk::ASK_AGY_SUCCESS);
        if !is_success || !is_succeeded {
            let said = field("error").or_else(|| field("status"));
            return Err(failed(AgentAsk::reason(said, stderr)));
        }
        let fork = field("conversation_id")
            .filter(|fork| !fork.is_empty())
            .unwrap_or_else(|| conversation.to_string());
        match field("response") {
            Some(answer) => Ok(AgentAnswer {
                answer: answer.trim_end().to_string(),
                fork,
                harness: "agy".to_string(),
            }),
            None => Err(failed(format!(
                "its output is not a result with a response: {}",
                AgentAsk::tail(stdout)
            ))),
        }
    }
}
