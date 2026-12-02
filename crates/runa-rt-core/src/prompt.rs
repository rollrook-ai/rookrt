use crate::machine::Machine;
use crate::state::Pending;
use crate::windows::Window;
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
    pub const MACHINE_JOB_MARK_END: &'static str = " of cookbook ";
    /// Codex's harness name, whose subagents are told their job by their task's name, and whose
    /// agent is not woken when a subagent finishes, so it waits for its subagents in its turn.
    const MACHINE_HARNESS_CODEX: &'static str = "codex";
    /// Antigravity's harness name, whose subagents are started with `invoke_subagent`.
    const MACHINE_HARNESS_AGY: &'static str = "agy";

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
        let cookbook = &self.state.cookbook;
        let mark = |file: &Option<String>, line: usize| {
            format!(
                "[cookbook {cookbook}, {}]",
                Machine::place_text(&self.program, file.as_deref(), line)
            )
        };
        match pending {
            Pending::Step {
                text,
                line,
                file,
                job: None,
                list_windows,
            } => format!(
                "{lead}{} {text}{}\n\nWhen this is done, end your turn; rook hands you the cookbook's next step.",
                mark(&file, line),
                Machine::windows_given(&list_windows)
            ),
            Pending::Step {
                line,
                file,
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
                    "{}{job_id}{}{cookbook}] You carry out task {name} of this cookbook for rook, which hands you its steps one at a time. Say you are ready and end your turn; then do each step it gives you, and end your turn after each.",
                    Machine::MACHINE_JOB_MARK,
                    Machine::MACHINE_JOB_MARK_END
                );
                format!(
                    "{lead}{} Start a subagent in the background ({}) for task {name}, with exactly this prompt:\n\n{prompt}\n\nDo not wait for it or do its work; once it is started, end your turn.",
                    mark(&file, line),
                    self.spawn_tool(&job_id)
                )
            }
            Pending::Ask {
                form,
                question,
                line,
                file,
                list_options,
                list_among,
                list_windows,
                rejected,
                ..
            } => {
                let again = match (&rejected, is_reminder) {
                    (Some(rejected), _) => format!(
                        "{} is not one of the options; answer with one of them. ",
                        Machine::quoted(rejected)
                    ),
                    (None, true) => "You have not answered yet. ".to_string(),
                    (None, false) => String::new(),
                };
                let choices = match (form, &list_among) {
                    (AskForm::Choice, _) => format!(
                        "\n\nThe options: {}",
                        list_options
                            .iter()
                            .map(|option| Machine::quoted(option))
                            .collect::<Vec<String>>()
                            .join(", ")
                    ),
                    (AskForm::Window | AskForm::Windows, Some(list_among)) => format!(
                        "\n\nThe windows, by number:\n{}",
                        list_among
                            .iter()
                            .enumerate()
                            .map(|(index, window)| format!("{}. {}", index + 1, window.described()))
                            .collect::<Vec<String>>()
                            .join("\n")
                    ),
                    (AskForm::Window | AskForm::Windows, None) => {
                        "\n\nPick among the windows on the screen.".to_string()
                    }
                    _ => String::new(),
                };
                format!(
                    "{lead}{} {again}{}, from what you know and can check now: {question}{choices}{}\n\nAnswer with: {}\nThen end your turn.",
                    mark(&file, line),
                    Machine::question_lead(form),
                    Machine::windows_given(&list_windows),
                    self.answer_hint(form, list_among.as_ref().map(Vec::len), job.as_deref())
                )
            }
            Pending::Sleep {
                until_ms,
                line,
                file,
            } => format!(
                "{lead}{} {}",
                mark(&file, line),
                self.sleep_text(until_ms, job.as_deref())
            ),
            Pending::Wait {
                list_jobs,
                line,
                file,
            } => {
                let names = list_jobs
                    .iter()
                    .filter_map(|job_id| self.state.map_jobs.get(job_id))
                    .map(|entry| entry.name.clone())
                    .collect::<Vec<String>>()
                    .join(", ");
                let how = if self.state.harness.as_deref() == Some(Machine::MACHINE_HARNESS_CODEX) {
                    "Wait for them with the wait_agent tool and do nothing else meanwhile; once they have finished, end your turn, and rook goes on."
                } else {
                    "Do nothing else meanwhile; end your turn now, and rook goes on as they finish."
                };
                format!(
                    "{lead}{} Wait for the subagents running {names} to finish. {how}",
                    mark(&file, line)
                )
            }
        }
    }

    /// How the session's agent starts a subagent for a job, in its harness's words: Codex is told
    /// to name the subagent's task for the job, which its rollout keeps as the subagent's
    /// `agent_path`, and to start it without the conversation so far; the others find the job in
    /// the prompt.
    fn spawn_tool(&self, job_id: &str) -> String {
        match self.state.harness.as_deref() {
            Some(Machine::MACHINE_HARNESS_CODEX) => {
                format!("the spawn_agent tool, with task_name \"{job_id}\" and fork_turns \"none\"")
            }
            Some(Machine::MACHINE_HARNESS_AGY) => "the invoke_subagent tool".to_string(),
            _ => "the Agent tool, run_in_background".to_string(),
        }
    }

    /// How the agent answers a question of a form: `runa-rt answer` finds the run from the agent's
    /// pane, so only a run in no session is named, and a subagent's job. A window question asked
    /// among a list of `count` windows is answered by number; one asked among every window on
    /// screen by app and title.
    pub(crate) fn answer_hint(
        &self,
        form: AskForm,
        count: Option<usize>,
        job: Option<&str>,
    ) -> String {
        let mut command = Machine::answer_command();
        if self.state.session_id.is_none() {
            command.push_str(&format!(" --run {}", self.state.run_id));
        }
        if let Some(job) = job {
            command.push_str(&format!(" --job {job}"));
        }
        let why = "--why \"<your reason>\"";
        match (form, count) {
            (AskForm::Yes, _) => format!("{command} yes {why}  (or: {command} no {why})"),
            (AskForm::List, _) => format!(
                "{command} --item \"<first>\" --item \"<second>\" ... {why}  (none: {command} --none {why})"
            ),
            (AskForm::Text, _) => format!("{command} --text \"<your answer>\" {why}"),
            (AskForm::Choice, _) => format!("{command} --choice \"<one of the options>\" {why}"),
            (AskForm::Window, Some(_)) => format!(
                "{command} --window <its number> {why}  (none fits: {command} --none {why})"
            ),
            (AskForm::Windows, Some(_)) => format!(
                "{command} --window <a number> --window <another> ... {why}  (none: {command} --none {why})"
            ),
            (AskForm::Window, None) => format!(
                "{command} --app \"<its app>\" --title \"<its title>\" {why}  (none fits: {command} --none {why})"
            ),
            (AskForm::Windows, None) => format!(
                "{command} --app \"<an app>\" --title \"<its title>\" --app ... --title ... {why}  (none: {command} --none {why})"
            ),
        }
    }

    /// How a question opens, by the answer it takes: a yes or no is judged, text is answered, a list
    /// is listed, a choice chosen, a window picked.
    pub(crate) fn question_lead(form: AskForm) -> &'static str {
        match form {
            AskForm::Yes => "Judge this",
            AskForm::Text => "Answer this",
            AskForm::List => "List these",
            AskForm::Choice => "Choose one option for this",
            AskForm::Window => "Pick the window this asks for",
            AskForm::Windows => "Pick the windows this asks for",
        }
    }

    /// What a step or question says of the windows its turn gives computer use on; empty for none.
    pub(crate) fn windows_given(list_windows: &[Window]) -> String {
        if list_windows.is_empty() {
            return String::new();
        }
        format!(
            "\n\nFor this turn you have computer use on exactly these windows, and no others: {}.",
            list_windows
                .iter()
                .map(Window::described)
                .collect::<Vec<String>>()
                .join("; ")
        )
    }

    /// A text in double quotes, as the agent is shown an option or an answer.
    pub(crate) fn quoted(text: &str) -> String {
        serde_json::to_string(text).unwrap_or_else(|_| format!("\"{text}\""))
    }

    /// The answer command, naming the running runa-rt by its full path when this is runa-rt, so an
    /// agent whose shell does not have it on its PATH still reaches it.
    pub fn answer_command() -> String {
        Machine::runtime_command(Machine::MACHINE_ANSWER_VERB)
    }

    /// A subcommand of the runtime as the agent runs it: through the running runa-rt's full path
    /// when the hook runs as runa-rt, so an agent whose shell lacks it on its PATH still reaches it.
    pub fn runtime_command(verb: &str) -> String {
        let program = std::env::current_exe()
            .ok()
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name == Machine::MACHINE_PROGRAM)
            })
            .map(|path| path.to_string_lossy().into_owned())
            .filter(|path| !path.contains(char::is_whitespace));
        match program {
            Some(path) => format!("{path} {verb}"),
            None => format!("{} {verb}", Machine::MACHINE_PROGRAM),
        }
    }

    /// What a question of a form wants, as an error says it.
    pub(crate) fn form_name(form: AskForm) -> &'static str {
        match form {
            AskForm::Yes => "yes or no",
            AskForm::List => "a list",
            AskForm::Text => "text",
            AskForm::Choice => "one of its options",
            AskForm::Window => "a window, or none",
            AskForm::Windows => "windows",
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
            if Machine::is_job_id(&id)
                && after[id.len()..].starts_with(Machine::MACHINE_JOB_MARK_END)
            {
                return Some(id);
            }
            rest = after;
        }
        None
    }

    /// Whether a text is a job's id as the run gives them: `j` and a number.
    pub fn is_job_id(text: &str) -> bool {
        text.len() > 1
            && text.starts_with('j')
            && text[1..]
                .chars()
                .all(|character| character.is_ascii_digit())
    }
}
