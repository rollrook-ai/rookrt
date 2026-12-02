use crate::dataflow::{DataFlow, FlowError, Point};
use crate::memory::{AgentMemory, MemoryFile, SkillInfo};
use crate::replay::Replay;
use crate::state::RunState;
use crate::transcript::{AgentEntry, Transcript};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// The code agent harness a run's agent runs in, as far as its transcript and memory go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentHarness {
    /// Claude Code.
    Claude,
    /// Codex.
    Codex,
    /// Antigravity CLI, `agy`.
    Agy,
}

/// Where a run's agent keeps its conversation and memory, as its hooks said: `agent.json` in the
/// run's directory.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRecord {
    /// The harness: `claude`, `codex` or `agy`.
    #[serde(default)]
    pub harness: Option<String>,
    /// The session's transcript.
    #[serde(default)]
    pub transcript: Option<String>,
    /// The directory the agent works in.
    #[serde(default)]
    pub cwd: Option<String>,
    /// The harness's config folder.
    #[serde(default)]
    pub config_dir: Option<String>,
    /// Each subagent's transcript, by its agent id.
    #[serde(rename = "subagents", default)]
    pub map_subagents: BTreeMap<String, String>,
    /// The harness's own id for the session's agent, when the host that runs the hooks names the
    /// session otherwise (`harness_session_id` in a hook's payload).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_session: Option<String>,
}

/// What to read of the agent's context: at a point, for the session's agent or a job's subagent,
/// and how many conversation entries at most.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentQuery {
    /// The point.
    pub point: Point,
    /// The job whose subagent's context to read; the session's own agent's for none.
    pub job: Option<String>,
    /// At most this many entries, the latest; [`AgentContext::AGENT_DEFAULT_LIMIT`] for none.
    pub limit: Option<usize>,
}

/// What the agent had in its context window at a point of a run, and the memory its harness
/// loads for its project: what the `agentContext` request gives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentContext {
    /// The harness: `claude`, `codex` or `agy`.
    pub harness: Option<String>,
    /// The model of the agent's last model call before the point, else the one its hooks named.
    pub model: Option<String>,
    /// The event the point is just after.
    pub seq: u64,
    /// That event's time; transcript lines after it are left out, but at the end.
    pub at_ms: u64,
    /// The transcript read.
    pub transcript: Option<String>,
    /// The tokens the context window held at the agent's last model call before the point.
    pub context_tokens: Option<u64>,
    /// The latest entries of the conversation, oldest first.
    #[serde(rename = "entries")]
    pub list_entries: Vec<AgentEntry>,
    /// How many entries before them are left out.
    pub omitted: usize,
    /// The memory files, in the order the harness loads them.
    #[serde(rename = "memory")]
    pub list_memory: Vec<MemoryFile>,
    /// The skills installed.
    #[serde(rename = "skills")]
    pub list_skills: Vec<SkillInfo>,
    /// Why the conversation could not be read, in one sentence; `null` when it was.
    pub problem: Option<String>,
}

impl AgentHarness {
    /// Where Antigravity CLI keeps its settings and conversations, from the home folder; no
    /// variable moves it.
    pub const AGENT_AGY_DATA_DIR: &'static str = ".gemini/antigravity-cli";
    /// Where Antigravity keeps the rules, skills and plugins of every project, from the home folder.
    pub const AGENT_AGY_CUSTOMIZATIONS_DIR: &'static str = ".gemini/config";

    /// The harness a name names: `claude`, `codex` or `agy`.
    pub fn named(name: &str) -> Option<AgentHarness> {
        match name {
            "claude" => Some(AgentHarness::Claude),
            "codex" => Some(AgentHarness::Codex),
            "agy" => Some(AgentHarness::Agy),
            _ => None,
        }
    }

    /// The harness's config folder from the environment: `CLAUDE_CONFIG_DIR` or `~/.claude`;
    /// `CODEX_HOME` or `~/.codex`; `~/.gemini/antigravity-cli` for Antigravity.
    pub fn config_dir(self) -> Option<PathBuf> {
        let (variable, folder) = match self {
            AgentHarness::Claude => (Some("CLAUDE_CONFIG_DIR"), ".claude"),
            AgentHarness::Codex => (Some("CODEX_HOME"), ".codex"),
            AgentHarness::Agy => (None, AgentHarness::AGENT_AGY_DATA_DIR),
        };
        variable
            .and_then(std::env::var_os)
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(folder)))
    }
}

impl AgentRecord {
    /// Take in what a later hook said: every field it gives replaces the kept one, and its
    /// subagents join the kept ones.
    ///
    /// # Returns
    ///
    /// Whether anything changed.
    pub fn merge(&mut self, newer: &AgentRecord) -> bool {
        let before = self.clone();
        let take = |kept: &mut Option<String>, given: &Option<String>| {
            if let Some(given) = given.as_ref().filter(|given| !given.is_empty()) {
                *kept = Some(given.clone());
            }
        };
        take(&mut self.harness, &newer.harness);
        take(&mut self.transcript, &newer.transcript);
        take(&mut self.cwd, &newer.cwd);
        take(&mut self.config_dir, &newer.config_dir);
        take(&mut self.harness_session, &newer.harness_session);
        for (agent_id, transcript) in &newer.map_subagents {
            if !agent_id.is_empty() && !transcript.is_empty() {
                self.map_subagents
                    .insert(agent_id.clone(), transcript.clone());
            }
        }
        *self != before
    }
}

impl AgentContext {
    /// How many entries are given when no limit is asked for.
    pub const AGENT_DEFAULT_LIMIT: usize = 200;
    /// How many entries are given at most.
    pub const AGENT_MAX_LIMIT: usize = 1000;
    /// How long the whole body may be, in characters of its JSON.
    pub const AGENT_BODY_MAX: usize = 200_000;
    /// How much of the body the memory files' texts may take together.
    pub const AGENT_MEMORY_BUDGET: usize = 96_000;
    /// How many skills are given at most.
    pub const AGENT_SKILLS_MAX: usize = 200;

    /// The entries newest first while they fit the body's budget, given back oldest first, and the
    /// memory texts while they fit theirs.
    fn fit(&mut self, list_entries: Vec<AgentEntry>, total: usize) {
        let mut memory_left = AgentContext::AGENT_MEMORY_BUDGET;
        for file in &mut self.list_memory {
            let (text, is_cut) = Transcript::cut(&file.text, memory_left);
            memory_left = memory_left.saturating_sub(text.chars().count());
            file.is_truncated |= is_cut;
            file.text = text;
        }
        self.list_skills.truncate(AgentContext::AGENT_SKILLS_MAX);
        let mut left = AgentContext::AGENT_BODY_MAX
            .saturating_sub(serde_json::to_string(self).map_or(0, |text| text.chars().count()));
        let mut list_taken = Vec::new();
        for entry in list_entries.into_iter().rev() {
            let size = serde_json::to_string(&entry).map_or(0, |text| text.chars().count()) + 1;
            if size > left {
                break;
            }
            left -= size;
            list_taken.push(entry);
        }
        list_taken.reverse();
        self.omitted = total - list_taken.len().min(total);
        self.list_entries = list_taken;
    }

    /// The transcript to read: the session's, or the subagent's that runs a job; a job run in
    /// its agent's own turn reads the session's.
    ///
    /// # Returns
    ///
    /// The transcript, or why there is none to read.
    ///
    /// # Errors
    ///
    /// [`FlowError::NoJob`] when the run has no such job.
    pub(crate) fn transcript_of(
        state: &RunState,
        record: &AgentRecord,
        job: Option<&str>,
    ) -> Result<Result<String, String>, FlowError> {
        let session = || {
            record.transcript.clone().ok_or_else(|| {
                "the run's hooks have not said where the agent's transcript is".to_string()
            })
        };
        let Some(job) = job else {
            return Ok(session());
        };
        let entry = state
            .map_jobs
            .get(job)
            .ok_or_else(|| FlowError::NoJob(job.to_string()))?;
        Ok(match (&entry.agent_id, entry.thread) {
            (Some(agent_id), _) => record.map_subagents.get(agent_id).cloned().ok_or_else(|| {
                format!("the hooks have not said where job {job}'s subagent keeps its transcript")
            }),
            (None, Some(_)) => Err(format!("no subagent has taken job {job} yet")),
            (None, None) => session(),
        })
    }
}

impl DataFlow<'_> {
    /// The agent's context and memory at a point: its conversation as its transcript had it then,
    /// and the memory files and skills its harness loads for its project now.
    ///
    /// # Arguments
    ///
    /// * `query` - the point, the job and the limit
    /// * `record` - where the run's hooks said the agent keeps its transcript; `None` when they
    ///   have said nothing, which the body's `problem` then says
    ///
    /// # Errors
    ///
    /// [`FlowError::NoPoint`] when the run never got there, [`FlowError::NoJob`] for a job it does
    /// not have, [`FlowError::Replay`] when its log does not replay. A transcript that cannot be
    /// read is not an error: the body says so in `problem`.
    pub fn agent_context(
        &self,
        query: &AgentQuery,
        record: Option<&AgentRecord>,
    ) -> Result<AgentContext, FlowError> {
        let seq = self.resolve(query.point)?;
        let machine = Replay::new(self.program, self.list_events).rebuild_to(Some(seq))?;
        let context = self.context_of(&machine, seq);
        let state = machine.state();
        let is_end = query.point == Point::End;
        let cut_ms = (!is_end).then_some(context.at_ms);
        let empty = AgentRecord::default();
        let record = record.unwrap_or(&empty);
        let harness_name = record.harness.clone().or_else(|| state.harness.clone());
        let harness = harness_name.as_deref().and_then(AgentHarness::named);
        let transcript = AgentContext::transcript_of(state, record, query.job.as_deref())?;
        let list_program_texts: Vec<String> = context
            .list_told
            .iter()
            .flat_map(|told| [told.prompt.clone(), told.text.clone()])
            .collect();
        let limit = query
            .limit
            .unwrap_or(AgentContext::AGENT_DEFAULT_LIMIT)
            .min(AgentContext::AGENT_MAX_LIMIT);
        let mut problem = None;
        let mut read = Transcript::default();
        match (harness, &transcript) {
            (None, _) => {
                problem = Some("the run does not say which harness its agent runs in".to_string());
            }
            (Some(_), Err(why)) => problem = Some(why.clone()),
            (Some(harness), Ok(path)) => {
                match Transcript::read(
                    harness,
                    &PathBuf::from(path),
                    cut_ms,
                    &list_program_texts,
                    limit,
                ) {
                    Ok(transcript) => read = transcript,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        problem = Some(format!("the transcript {path} cannot be read: {error}"));
                    }
                }
            }
        }
        let memory = harness.and_then(|harness| {
            let config_dir = record
                .config_dir
                .as_ref()
                .map(PathBuf::from)
                .or_else(|| harness.config_dir())?;
            let cwd = record.cwd.clone().unwrap_or_else(|| state.project.clone());
            Some(AgentMemory {
                harness,
                cwd: PathBuf::from(cwd),
                config_dir,
            })
        });
        let mut body = AgentContext {
            harness: harness_name,
            model: read.model.clone().or_else(|| state.model.clone()),
            seq,
            at_ms: context.at_ms,
            transcript: transcript.ok(),
            context_tokens: read.context_tokens,
            list_entries: Vec::new(),
            omitted: 0,
            list_memory: memory
                .as_ref()
                .map(|memory| memory.files(cut_ms))
                .unwrap_or_default(),
            list_skills: memory.as_ref().map(AgentMemory::skills).unwrap_or_default(),
            problem,
        };
        let total = read.total;
        body.fit(std::mem::take(&mut read.list_entries), total);
        Ok(body)
    }
}
