use crate::machine::Machine;
use crate::state::Pending;
use runa_bin::AskForm;

impl Machine {
    /// The command the agent answers a question with.
    pub const MACHINE_ANSWER_COMMAND: &'static str = "runa-rt answer";
    /// The runtime's program name, and its subcommand that answers a question.
    const MACHINE_PROGRAM: &'static str = "runa-rt";
    const MACHINE_ANSWER_VERB: &'static str = "answer";
    /// What marks a subagent's prompt as a job of the run, its id after it.
    pub const MACHINE_JOB_MARK: &'static str = "[rook job ";
    /// What follows a job's id in its mark.
    pub const MACHINE_JOB_MARK_END: &'static str = " of playbook ";

    /// What to hand a thread's agent for what the thread waits on, the notices it has not heard
    /// first; empty when it waits on nothing.
    pub(crate) fn prompt_for(&mut self, thread: usize) -> String {
        let Some(entry) = self.thread(thread) else {
            return String::new();
        };
        let Some(pending) = entry.pending.clone() else {
            return String::new();
        };
        let is_reminder = entry.reminders > 0;
        let job = entry.job.clone();
        let notices = self.take_notices(thread);
        let lead = if notices.is_empty() {
            String::new()
        } else {
            format!("{notices}\n\n")
        };
        let playbook = &self.state.playbook;
        match pending {
            Pending::Step {
                text,
                line,
                job: None,
            } => format!(
                "{lead}[playbook {playbook}, line {line}] {text}\n\nWhen this is done, end your turn; rook hands you the playbook's next step."
            ),
            Pending::Step {
                line,
                job: Some(job_id),
                ..
            } => {
                let name = self
                    .state
                    .map_jobs
                    .get(&job_id)
                    .map(|entry| entry.name.clone())
                    .unwrap_or_default();
                let prompt = format!(
                    "{}{job_id}{}{playbook}] You carry out task {name} of this playbook for rook, which hands you its steps one at a time. Say you are ready and end your turn; then do each step it gives you, and end your turn after each.",
                    Machine::MACHINE_JOB_MARK,
                    Machine::MACHINE_JOB_MARK_END
                );
                format!(
                    "{lead}[playbook {playbook}, line {line}] Start a subagent in the background (the Agent tool, run_in_background) for task {name}, with exactly this prompt:\n\n{prompt}\n\nDo not wait for it or do its work; once it is started, end your turn."
                )
            }
            Pending::Ask {
                form,
                question,
                line,
                ..
            } => {
                let again = if is_reminder {
                    "You have not answered yet. "
                } else {
                    ""
                };
                format!(
                    "{lead}[playbook {playbook}, line {line}] {again}{}, from what you know and can check now: {question}\n\nAnswer with: {}\nThen end your turn.",
                    Machine::question_lead(form),
                    self.answer_hint(form, job.as_deref())
                )
            }
            Pending::Wait { list_jobs, line } => {
                let names = list_jobs
                    .iter()
                    .filter_map(|job_id| self.state.map_jobs.get(job_id))
                    .map(|entry| entry.name.clone())
                    .collect::<Vec<String>>()
                    .join(", ");
                format!(
                    "{lead}[playbook {playbook}, line {line}] Wait for the subagents running {names} to finish. Do nothing else meanwhile; end your turn now, and rook goes on as they finish."
                )
            }
        }
    }

    /// How the agent answers a question of a form: `runa-rt answer` finds the run from the agent's
    /// pane, so only a run in no session is named, and a subagent's job.
    pub(crate) fn answer_hint(&self, form: AskForm, job: Option<&str>) -> String {
        let mut command = Machine::answer_command();
        if self.state.session_id.is_none() {
            command.push_str(&format!(" --run {}", self.state.run_id));
        }
        if let Some(job) = job {
            command.push_str(&format!(" --job {job}"));
        }
        match form {
            AskForm::Yes => format!(
                "{command} yes --why \"<your reason>\"  (or: {command} no --why \"<your reason>\")"
            ),
            AskForm::List => format!(
                "{command} --item \"<first>\" --item \"<second>\" ... --why \"<your reason>\"  (none: {command} --none --why \"<reason>\")"
            ),
            AskForm::Text => {
                format!("{command} --text \"<your answer>\" --why \"<your reason>\"")
            }
        }
    }

    /// How a question opens, by the answer it takes: a yes or no is judged, text is answered, a list
    /// is listed.
    pub(crate) fn question_lead(form: AskForm) -> &'static str {
        match form {
            AskForm::Yes => "Judge this",
            AskForm::Text => "Answer this",
            AskForm::List => "List these",
        }
    }

    /// The answer command, naming the running runa-rt by its full path when this is runa-rt, so an
    /// agent whose shell does not have it on its PATH still reaches it.
    pub fn answer_command() -> String {
        let program = std::env::current_exe()
            .ok()
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name == Machine::MACHINE_PROGRAM)
            })
            .map(|path| path.to_string_lossy().into_owned())
            .filter(|path| !path.contains(char::is_whitespace));
        match program {
            Some(path) => format!("{path} {}", Machine::MACHINE_ANSWER_VERB),
            None => Machine::MACHINE_ANSWER_COMMAND.to_string(),
        }
    }

    /// What a question of a form wants, as an error says it.
    pub(crate) fn form_name(form: AskForm) -> &'static str {
        match form {
            AskForm::Yes => "yes or no",
            AskForm::List => "a list",
            AskForm::Text => "text",
        }
    }

    /// The job a subagent's prompt names, from the head of its transcript.
    ///
    /// # Returns
    ///
    /// The first job id marked in the text, or `None`.
    pub fn job_in_prompt(text: &str) -> Option<String> {
        let mut rest = text;
        while let Some(start) = rest.find(Machine::MACHINE_JOB_MARK) {
            let after = &rest[start + Machine::MACHINE_JOB_MARK.len()..];
            let id: String = after
                .chars()
                .take_while(|character| character.is_ascii_alphanumeric())
                .collect();
            let is_job = id.len() > 1
                && id.starts_with('j')
                && id[1..].chars().all(|character| character.is_ascii_digit());
            if is_job && after[id.len()..].starts_with(Machine::MACHINE_JOB_MARK_END) {
                return Some(id);
            }
            rest = after;
        }
        None
    }
}
