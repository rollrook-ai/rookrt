use crate::state::Job;
use runa_bin::{AgentField, Constant, GlobalId, RunaBin, ValueField};
use runa_eval::{Failure, Host};
use std::collections::BTreeMap;

/// What an expression of a running frame reads from outside the frame: the program's globals, the
/// run's prompt and agent, the frame's subject and error, and the run's jobs.
pub(crate) struct RunHost<'a> {
    pub(crate) program: &'a RunaBin,
    pub(crate) map_jobs: &'a BTreeMap<String, Job>,
    pub(crate) prompt: &'a str,
    pub(crate) harness: Option<&'a str>,
    pub(crate) model: Option<&'a str>,
    pub(crate) subject: String,
    pub(crate) error: String,
}

impl RunHost<'_> {
    /// Where Codex and Antigravity agents find the skills a cookbook installs, from the project.
    pub(crate) const HOST_SHARED_SKILLS: &'static str = ".agents/skills";
    /// Where Claude Code agents, and agents of a harness not yet named, find them.
    pub(crate) const HOST_CLAUDE_SKILLS: &'static str = ".claude/skills";
    /// The harnesses whose skills live in [`RunHost::HOST_SHARED_SKILLS`].
    const HOST_SHARED_SKILLS_HARNESSES: [&'static str; 2] = ["codex", "agy"];

    /// The folder, from the project, an agent of a harness finds installed skills in.
    pub(crate) fn skills_folder(harness: Option<&str>) -> &'static str {
        if harness.is_some_and(|harness| RunHost::HOST_SHARED_SKILLS_HARNESSES.contains(&harness)) {
            RunHost::HOST_SHARED_SKILLS
        } else {
            RunHost::HOST_CLAUDE_SKILLS
        }
    }
}

impl Host for RunHost<'_> {
    fn global(&self, global: GlobalId) -> Option<Constant> {
        self.program
            .list_globals
            .get(global.0)
            .map(|entry| entry.value.clone())
    }

    fn prompt(&self) -> Result<String, Failure> {
        Ok(self.prompt.to_string())
    }

    fn subject(&self) -> Result<String, Failure> {
        Ok(self.subject.clone())
    }

    fn error(&self) -> Result<String, Failure> {
        Ok(self.error.clone())
    }

    fn agent(&self, field: AgentField) -> Result<String, Failure> {
        Ok(match field {
            AgentField::Model => self.model,
            AgentField::Harness => self.harness,
        }
        .unwrap_or_default()
        .to_string())
    }

    fn job(&mut self, id: &str, field: ValueField) -> Result<Constant, Failure> {
        let job = self
            .map_jobs
            .get(id)
            .ok_or_else(|| Failure::base(format!("this run has no job {id}")))?;
        let is_done = job.status.is_done();
        match field {
            ValueField::Done => Ok(Constant::Bool { value: is_done }),
            ValueField::Error => Ok(Constant::str(job.error.clone())),
            ValueField::Result if !is_done => Err(Failure::base(format!(
                "job {id} of task {} has not ended; Wait for it before reading its result",
                job.name
            ))),
            ValueField::Result => match &job.failure {
                Some(failure) => Err(failure.clone()),
                None => Ok(job.result.clone().unwrap_or(Constant::None)),
            },
            ValueField::Ok
            | ValueField::Out
            | ValueField::Code
            | ValueField::App
            | ValueField::Title
            | ValueField::Message => Err(Failure::type_error(
                "a Job has only the fields result, error and done",
            )),
        }
    }

    fn skill_text(&self, name: &str, _path: &str) -> String {
        format!(
            "the skill {name}, at {}/{name}/SKILL.md",
            RunHost::skills_folder(self.harness)
        )
    }
}
