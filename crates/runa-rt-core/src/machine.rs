use crate::debug::PauseReason;
use crate::error::RunError;
use crate::event::{Event, EventBody, Input, Location, SubagentTurn, ToldKind, WrittenBy};
use crate::glob::Glob;
use crate::shell::Shell;
use crate::state::{
    AnswerValue, AnsweredBy, Caller, Frame, FrameEntry, GivenAnswer, JobStatus, Mode, Pending,
    Place, QueuedHandler, RunOptions, RunState, RunStatus, Thread,
};
use crate::typed::Typed;
use runa_bin::{Constant, Event as HandlerEvent, FunctionId, Op, RunaBin, Slot, TypeSpec};
use runa_eval::{Budget, ConstantHost, Evaluator, Failure, Frame as Memory};
use std::collections::BTreeMap;

/// A run of a program: its state, and the events it has written since they were last taken. Every
/// change to the state comes from an [`Input`] given to [`Machine::apply`], which writes the input
/// and then each of its effects as events; replaying the inputs against the same program gives the
/// same events and the same state.
#[derive(Debug, Clone)]
pub struct Machine {
    pub(crate) program: RunaBin,
    pub(crate) state: RunState,
    pub(crate) list_events: Vec<Event>,
    pub(crate) now_ms: u64,
    pub(crate) pause_at: Option<u64>,
    pub(crate) is_halted: bool,
    pub(crate) stop_at: Option<u64>,
    pub(crate) is_stopped: bool,
    pub(crate) budget: Budget,
    pub(crate) budget_refills: usize,
}

/// What the run reaches outside itself through as an input is applied: the shell its commands run
/// in, and the time the input arrived, which every event it writes carries.
pub struct Env<'a> {
    /// Where `sh` commands run.
    pub shell: &'a mut dyn Shell,
    /// When the input arrived, in milliseconds since the Unix epoch.
    pub now_ms: u64,
}

/// What applying an input gives back to the hook, the agent or the debugger.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reply {
    /// What to hand the agent to keep it going, when the program has something for it.
    pub text: Option<String>,
    /// What to tell the agent as a turn begins: the rules, or what changed in them.
    pub context: Option<String>,
    /// Warnings `warn` noted, for the user.
    pub list_warnings: Vec<String>,
    /// The thread `text` is for: 0 for the session's own agent.
    pub thread: usize,
    /// The job `text` is for, when it is a subagent's.
    pub job: Option<String>,
}

impl Machine {
    /// The most instructions run between two yields however the program catches the failures its
    /// step budget raises; past it the run gives up.
    pub const MACHINE_INSTRUCTIONS_MAX: usize = 5_000_000;
    /// How many times between two yields a program may catch the failure of its step budget, each
    /// time given a full budget again to handle it; past it the run gives up.
    pub const MACHINE_BUDGET_REFILLS_MAX: usize = 3;
    /// What `print` joins its values with when it is given no separator.
    pub const MACHINE_PRINT_SEPARATOR: &'static str = " ";
    /// How many times an unanswered question is asked again before its frame ends on an error.
    pub const MACHINE_REMINDERS_MAX: usize = 3;
    /// The harnesses whose agents start subagents the runtime can drive: Claude Code's and Codex's
    /// end their turns through `SubagentStop`, Antigravity's through their own conversation's
    /// `Stop`.
    pub const MACHINE_SUBAGENT_HARNESSES: [&'static str; 3] = ["claude", "codex", "agy"];
    /// The tools that edit a file, by the names the harnesses give them: Claude Code's, Codex's and
    /// Antigravity's.
    pub const MACHINE_EDIT_TOOLS: [&'static str; 11] = [
        "Edit",
        "Write",
        "MultiEdit",
        "NotebookEdit",
        "apply_patch",
        "write_to_file",
        "replace_file_content",
        "multi_replace_file_content",
        "write_file",
        "edit_file",
        "notebook_edit",
    ];
    /// The tools that run a command.
    pub const MACHINE_COMMAND_TOOLS: [&'static str; 4] =
        ["Bash", "shell", "exec_command", "run_command"];
    /// The keys a tool's input names an edited file under.
    pub const MACHINE_PATH_KEYS: [&'static str; 6] = [
        "file_path",
        "notebook_path",
        "path",
        "TargetFile",
        "Path",
        "AbsolutePath",
    ];
    /// The keys a tool's input names a command under.
    pub const MACHINE_COMMAND_KEYS: [&'static str; 3] = ["command", "cmd", "CommandLine"];
    /// The lines of an `apply_patch` patch that name a file it touches.
    pub const MACHINE_PATCH_FILE_MARKS: [&'static str; 3] =
        ["*** Add File: ", "*** Update File: ", "*** Delete File: "];
    /// The line a patch begins with.
    pub const MACHINE_PATCH_BEGIN: &'static str = "*** Begin Patch";
    /// The commands that apply a patch when a harness runs one through its shell tool.
    pub const MACHINE_PATCH_COMMANDS: [&'static str; 2] = ["apply_patch", "applypatch"];
    /// What joins the hashes of a program's sources in the hash its state is kept against.
    pub const MACHINE_HASH_JOIN: &'static str = "+";
    /// What a Runa source file's name ends in.
    pub const MACHINE_SOURCE_SUFFIX: &'static str = ".runa";
    /// What separates the parts of what the agent is told at once: the rules, the prompt, a step.
    pub const MACHINE_PART_SEPARATOR: &'static str = "\n\n";

    /// Start a run: write its start, and queue its start task and `on start` handlers. Nothing runs
    /// until the agent's next turn ends; a run in debug mode that stops on entry stops first, and
    /// nothing runs until the debugger goes on.
    ///
    /// # Errors
    ///
    /// None in practice; the start is checked as every input is.
    pub fn start(
        program: RunaBin,
        options: RunOptions,
        env: &mut Env,
    ) -> Result<Machine, RunError> {
        let mut machine = Machine::unstarted(program, &options);
        machine.apply(
            Input::Start {
                options: Box::new(options),
            },
            env,
        )?;
        Ok(machine)
    }

    /// A run that has not started, to give its start to: what a replay begins from.
    pub fn unstarted(program: RunaBin, options: &RunOptions) -> Machine {
        let state = RunState::new(options, &Machine::program_hash(&program));
        Machine {
            program,
            state,
            list_events: Vec::new(),
            now_ms: 0,
            pause_at: None,
            is_halted: false,
            stop_at: None,
            is_stopped: false,
            budget: Budget::new(),
            budget_refills: 0,
        }
    }

    /// A run from a saved state, to go on with.
    ///
    /// # Errors
    ///
    /// [`RunError::ProgramMismatch`] when the state was saved against another program.
    pub fn from_state(program: RunaBin, state: RunState) -> Result<Machine, RunError> {
        let program_hash = Machine::program_hash(&program);
        if state.program_hash != program_hash {
            return Err(RunError::ProgramMismatch {
                expected: state.program_hash,
                found: program_hash,
            });
        }
        Ok(Machine {
            program,
            state,
            list_events: Vec::new(),
            now_ms: 0,
            pause_at: None,
            is_halted: false,
            stop_at: None,
            is_stopped: false,
            budget: Budget::new(),
            budget_refills: 0,
        })
    }

    /// The hash a run's state is kept against: the hash of a program's one source, or the hashes of
    /// its sources, in order, joined by `+`.
    pub fn program_hash(program: &RunaBin) -> String {
        program
            .list_sources
            .iter()
            .map(|source| source.hash.as_str())
            .collect::<Vec<&str>>()
            .join(Machine::MACHINE_HASH_JOIN)
    }

    /// The run's state.
    pub fn state(&self) -> &RunState {
        &self.state
    }

    /// The program the run runs.
    pub fn program(&self) -> &RunaBin {
        &self.program
    }

    /// The events written since they were last taken, for the log.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.list_events)
    }

    /// The events written since they were last taken.
    pub fn events(&self) -> &[Event] {
        &self.list_events
    }

    /// Stop running instructions once the run has written the event of a sequence number, leaving
    /// its state as it was just after that event: what a replay to a point does.
    pub fn stop_at(&mut self, seq: u64) {
        self.stop_at = Some(seq);
        self.is_stopped = self.state.seq >= seq;
    }

    /// Whether the run has reached the event it was told to stop at.
    pub fn is_stopped(&self) -> bool {
        self.is_stopped
    }

    /// Apply one input: write it, then move the run on as it says.
    ///
    /// # Errors
    ///
    /// A [`RunError`] when the input does not fit the run now (an answer with no question waiting,
    /// a debugger command in use mode, …); the run is then left as it was and nothing is written.
    pub fn apply(&mut self, input: Input, env: &mut Env) -> Result<Reply, RunError> {
        self.check(&input)?;
        self.now_ms = env.now_ms;
        let shell = &mut *env.shell;
        self.emit(
            0,
            EventBody::Input {
                input: input.clone(),
            },
        );
        if !matches!(input, Input::Start { .. }) {
            self.tick_timers();
        }
        let mut reply = Reply::default();
        match input {
            Input::Start { options } => self.begin(&options),
            Input::Harness { harness, model } => {
                self.state.harness = harness;
                self.state.model = model;
            }
            Input::Context {
                is_session_start,
                prompt,
            } => reply.context = self.tell_context(is_session_start, prompt.as_deref()),
            Input::Tool {
                tool_name,
                tool_input,
                agent_id,
            } => self.note_tool(&tool_name, &tool_input, agent_id.as_deref()),
            Input::TurnEnded { .. } => reply.text = self.end_turn(0, shell),
            Input::SubagentTurnEnded(turn) => reply = self.end_subagent_turn(&turn, shell),
            Input::Answer { job, answer } => self.take_answer(job.as_deref(), answer),
            Input::Debug { command } => reply = self.debug(command, shell),
            Input::Resume => reply = self.resume_paused(shell, "resume"),
            Input::Tick { job } => reply = self.tick(job.as_deref(), shell),
            Input::Hold { job } => reply = self.hold(job.as_deref()),
            Input::Stop => self.stop(),
            Input::WakeMissed { due_ms, tries } => self.note_wake_missed(due_ms, tries),
        }
        if reply.thread == 0
            && let Some(text) = reply.text.take()
        {
            reply.text = Some(match self.tell_prompt() {
                Some(notice) => format!("{notice}{}{text}", Machine::MACHINE_PART_SEPARATOR),
                None => text,
            });
        }
        if self.is_halted && !self.is_stopped {
            let thread = self.list_events.last().map_or(0, |event| event.thread);
            self.halt(thread);
        }
        for thread in &mut self.state.list_threads {
            reply.list_warnings.append(&mut thread.list_warnings);
        }
        self.refresh_status();
        Ok(reply)
    }

    fn check(&self, input: &Input) -> Result<(), RunError> {
        match input {
            Input::Start { .. } if self.state.seq > 0 => Err(RunError::AlreadyStarted),
            Input::Start { options } => {
                Machine::start_arguments(&self.program, &options.map_args).map(|_| ())
            }
            _ if self.state.seq == 0 => Err(RunError::NotStarted),
            Input::Answer { job, answer } => self.check_answer(
                job.as_deref(),
                &answer.value,
                answer.by != AnsweredBy::Agent,
            ),
            Input::Debug { command } => self.check_debug(command),
            Input::Resume if self.state.status != RunStatus::Paused => Err(RunError::NotPaused),
            Input::Tick { job } => self.thread_of_job(job.as_deref()).map(|_| ()),
            Input::Hold { job } => match self.due_at(self.thread_of_job(job.as_deref())?) {
                Some(_) => Ok(()),
                None => Err(RunError::NotSleeping),
            },
            Input::Stop if self.state.status == RunStatus::Stopped => Err(RunError::Stopped),
            _ => Ok(()),
        }
    }

    /// Read a run's arguments from the JSON object given at launch, which maps a parameter of the
    /// task `start` names to its text: a string as it is, any other JSON value as its JSON text,
    /// which a parameter annotated `list`, `dict`, `tuple`, `int`, `float` or `bool` reads.
    ///
    /// - Parameter map_json: the object given at launch
    /// - Returns: the arguments' texts, by parameter name
    pub fn arguments_from_json(
        map_json: &serde_json::Map<String, serde_json::Value>,
    ) -> BTreeMap<String, String> {
        map_json
            .iter()
            .map(|(name, value)| {
                let text = match value {
                    serde_json::Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                (name.clone(), text)
            })
            .collect()
    }

    /// The name of the task `start` names, empty when there is none.
    pub fn start_task_name(program: &RunaBin) -> String {
        program
            .start
            .and_then(|start| program.function(start.function))
            .map(|function| function.name.clone())
            .unwrap_or_default()
    }

    /// The names of the start task's parameters, in order; empty when the program starts no task.
    pub fn start_parameters(program: &RunaBin) -> Vec<String> {
        program
            .start
            .and_then(|start| program.function(start.function))
            .map(|function| {
                function
                    .list_params
                    .iter()
                    .map(|param| param.name.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The start task's arguments as its frame takes them: each parameter's text read as its
    /// annotation says, or its default where the launch left it out, checked against its
    /// annotation.
    ///
    /// # Errors
    ///
    /// [`RunError::MissingArgument`] for a parameter with no default left out,
    /// [`RunError::BadArgument`] for a text its parameter's type does not read, or a value that
    /// does not hold to its annotation, and [`RunError::UnknownArgument`] for a name the task does
    /// not take.
    pub fn start_arguments(
        program: &RunaBin,
        map_args: &BTreeMap<String, String>,
    ) -> Result<Vec<Constant>, RunError> {
        let Some(task) = program
            .start
            .and_then(|start| program.function(start.function))
        else {
            return if map_args.is_empty() {
                Ok(Vec::new())
            } else {
                Err(RunError::ArgumentsWithoutStart)
            };
        };
        let list_params = Machine::start_parameters(program);
        if let Some(name) = map_args.keys().find(|name| !list_params.contains(name)) {
            return Err(RunError::UnknownArgument {
                task: task.name.clone(),
                name: name.clone(),
                takes: if list_params.is_empty() {
                    "none".to_string()
                } else {
                    list_params.join(", ")
                },
            });
        }
        let mut list_args = Vec::new();
        for param in &task.list_params {
            let spec = param.type_spec.clone().unwrap_or(TypeSpec::Str);
            let bad = |message: String| RunError::BadArgument {
                task: task.name.clone(),
                parameter: param.name.clone(),
                message,
            };
            let constant = match (map_args.get(&param.name), &param.default) {
                (Some(text), _) => Evaluator::<ConstantHost<'_>>::parse_argument(text, &spec)
                    .map_err(|failure| bad(failure.message))?,
                (None, Some(default)) => default.clone(),
                (None, None) => {
                    return Err(RunError::MissingArgument {
                        task: task.name.clone(),
                        parameter: param.name.clone(),
                    });
                }
            };
            let mut memory = Memory::new(0);
            let value = Typed::into_frame(&mut memory, &constant);
            let mut host = ConstantHost::new(&[]);
            let mut budget = Budget::new();
            let evaluator = Evaluator::new(&mut memory, &mut host, &mut budget);
            if !evaluator.check_type(&value, &spec) {
                return Err(bad(format!(
                    "{} is not {}",
                    evaluator.repr_of(&value),
                    Typed::spec_text(&spec)
                )));
            }
            list_args.push(constant);
        }
        Ok(list_args)
    }

    fn begin(&mut self, options: &RunOptions) {
        if self.state.mode == Mode::Debug && options.stops_on_entry {
            self.pause(0, PauseReason::Entry);
        }
        if let Some(pause_at) = options.fork.as_ref().and_then(|origin| origin.pause_at) {
            self.pause_at = Some(pause_at);
            self.is_halted = self.state.seq >= pause_at;
        }
        if let Some(start) = self.program.start {
            self.push_frame(
                0,
                FrameEntry {
                    function: start.function,
                    list_args: Machine::start_arguments(&self.program, &options.map_args)
                        .unwrap_or_default(),
                    caller: Caller::Start,
                    subject: String::new(),
                },
            );
        }
        let list_start: Vec<usize> = self
            .program
            .list_handlers
            .iter()
            .enumerate()
            .filter(|(_, handler)| handler.event == HandlerEvent::Start)
            .map(|(index, _)| index)
            .collect();
        for handler in list_start {
            self.queue(
                0,
                QueuedHandler {
                    handler,
                    subject: String::new(),
                },
            );
        }
    }

    fn tell_context(&mut self, is_session_start: bool, prompt: Option<&str>) -> Option<String> {
        let mut is_opening = false;
        if let Some(prompt) = prompt.filter(|_| !is_session_start) {
            is_opening = self.take_submitted(prompt);
            self.state.is_idle_fired = false;
            let list_matching: Vec<usize> = self
                .program
                .list_handlers
                .iter()
                .enumerate()
                .filter(|(_, handler)| {
                    handler.event == HandlerEvent::Prompt
                        && handler
                            .pattern
                            .as_deref()
                            .is_none_or(|pattern| prompt.contains(pattern))
                })
                .map(|(index, _)| index)
                .collect();
            for handler in list_matching {
                self.queue(
                    0,
                    QueuedHandler {
                        handler,
                        subject: prompt.to_string(),
                    },
                );
            }
        }
        let is_told = self.state.is_ruled;
        self.state.is_ruled = true;
        let text = if is_told && !is_session_start {
            self.take_notices(0)
        } else {
            let rules = self.rules_in_force(0);
            self.take_notices(0);
            if rules.is_empty() {
                String::new()
            } else {
                format!(
                    "Standing rules of cookbook {}:\n{rules}",
                    self.state.cookbook
                )
            }
        };
        let mut list_parts = Vec::new();
        if !text.is_empty() {
            self.emit(
                0,
                EventBody::Told {
                    what: ToldKind::Rules,
                    text: text.clone(),
                    prompt: text.clone(),
                },
            );
            list_parts.push(text);
        }
        if !is_session_start {
            list_parts.extend(self.tell_prompt());
        }
        if is_opening {
            list_parts.push(self.tell_opening());
        }
        if list_parts.is_empty() {
            return None;
        }
        Some(list_parts.join(Machine::MACHINE_PART_SEPARATOR))
    }

    fn note_tool(
        &mut self,
        tool_name: &str,
        tool_input: &serde_json::Value,
        agent_id: Option<&str>,
    ) {
        let thread = agent_id
            .and_then(|agent_id| {
                self.state
                    .map_jobs
                    .values()
                    .find(|job| job.agent_id.as_deref() == Some(agent_id))
                    .and_then(|job| job.thread)
            })
            .unwrap_or(0);
        let mut list_due = Vec::new();
        if Machine::MACHINE_EDIT_TOOLS.contains(&tool_name) {
            for path in self.edited_paths(tool_input) {
                list_due.extend(self.matching(HandlerEvent::Edit, &path));
            }
        } else if Machine::MACHINE_COMMAND_TOOLS.contains(&tool_name) {
            let command = Machine::MACHINE_COMMAND_KEYS
                .iter()
                .find_map(|key| tool_input.get(key))
                .map(|command| match command {
                    serde_json::Value::String(text) => text.clone(),
                    serde_json::Value::Array(list_parts) => list_parts
                        .iter()
                        .map(|part| {
                            part.as_str()
                                .map_or_else(|| part.to_string(), str::to_string)
                        })
                        .collect::<Vec<String>>()
                        .join(" "),
                    other => other.to_string(),
                })
                .unwrap_or_default();
            if Machine::is_patch_command(&command) {
                for path in self.patch_paths(&command) {
                    list_due.extend(self.matching(HandlerEvent::Edit, &path));
                }
            } else {
                list_due.extend(self.matching(HandlerEvent::Command, &command));
            }
        }
        for entry in list_due {
            self.queue(thread, entry);
        }
    }

    fn edited_paths(&self, tool_input: &serde_json::Value) -> Vec<String> {
        let named = Machine::MACHINE_PATH_KEYS
            .iter()
            .find_map(|key| tool_input.get(key).and_then(serde_json::Value::as_str))
            .filter(|path| !path.is_empty());
        if let Some(path) = named {
            return vec![self.relative_to_project(path)];
        }
        let list_texts: Vec<&str> = match tool_input {
            serde_json::Value::String(text) => vec![text.as_str()],
            serde_json::Value::Object(map_fields) => map_fields
                .values()
                .flat_map(|value| match value {
                    serde_json::Value::Array(list_parts) => list_parts
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .collect::<Vec<&str>>(),
                    other => other.as_str().into_iter().collect(),
                })
                .collect(),
            _ => Vec::new(),
        };
        list_texts
            .into_iter()
            .flat_map(|text| self.patch_paths(text))
            .collect()
    }

    /// Whether a command run through a shell tool applies a patch, as `apply_patch` with the patch.
    fn is_patch_command(command: &str) -> bool {
        command.contains(Machine::MACHINE_PATCH_BEGIN)
            && command
                .split(|c: char| {
                    c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | '\'' | '"')
                })
                .any(|word| Machine::MACHINE_PATCH_COMMANDS.contains(&word))
    }

    /// The files a patch adds, updates or deletes, relative to the project, in the order it names them.
    fn patch_paths(&self, text: &str) -> Vec<String> {
        text.lines()
            .filter_map(|line| {
                Machine::MACHINE_PATCH_FILE_MARKS
                    .iter()
                    .find_map(|mark| line.trim_start().strip_prefix(mark))
            })
            .map(|path| self.relative_to_project(path.trim()))
            .collect()
    }

    fn relative_to_project(&self, path: &str) -> String {
        let project = self.state.project.trim_end_matches('/');
        path.strip_prefix(project)
            .and_then(|rest| rest.strip_prefix('/'))
            .unwrap_or(path)
            .to_string()
    }

    fn matching(&self, event: HandlerEvent, subject: &str) -> Vec<QueuedHandler> {
        if subject.is_empty() {
            return Vec::new();
        }
        self.program
            .list_handlers
            .iter()
            .enumerate()
            .filter(|(_, handler)| {
                handler.event == event
                    && handler.pattern.as_deref().is_some_and(|pattern| {
                        Glob::matches(pattern, subject, event == HandlerEvent::Edit)
                    })
            })
            .map(|(handler, _)| QueuedHandler {
                handler,
                subject: subject.to_string(),
            })
            .collect()
    }

    pub(crate) fn queue(&mut self, thread: usize, entry: QueuedHandler) {
        let Some(queue_thread) = self.state.list_threads.get_mut(thread) else {
            return;
        };
        if queue_thread
            .list_queue
            .iter()
            .any(|queued| queued.handler == entry.handler && queued.subject == entry.subject)
        {
            return;
        }
        queue_thread.list_queue.push(entry.clone());
        let (event, name) = self
            .program
            .list_handlers
            .get(entry.handler)
            .map_or((HandlerEvent::Idle, String::new()), |handler| {
                (handler.event, handler.name.clone())
            });
        self.emit(
            thread,
            EventBody::HandlerQueued {
                handler: entry.handler,
                name,
                event,
                subject: entry.subject,
            },
        );
    }

    pub(crate) fn take_answer(&mut self, job: Option<&str>, answer: GivenAnswer) {
        let Ok(thread) = self.thread_of_job(job) else {
            return;
        };
        let has_pending = self
            .thread(thread)
            .is_some_and(|entry| entry.pending.is_some());
        if !has_pending && answer.by != AnsweredBy::Agent {
            let Some(unasked) = self.ask_at_stop(thread) else {
                return;
            };
            if let Some(entry) = self.thread_mut(thread) {
                entry.reminders = 0;
                entry.pending = Some(unasked);
            }
        }
        let Some(Pending::Ask {
            form,
            question,
            answer: given,
            ..
        }) = self
            .state
            .list_threads
            .get_mut(thread)
            .and_then(|entry| entry.pending.as_mut())
        else {
            return;
        };
        *given = Some(answer.clone());
        let form = *form;
        let question = question.clone();
        self.emit(
            thread,
            EventBody::Answered {
                question,
                form,
                answer,
            },
        );
    }

    /// Check an answer against the question a thread waits on, or, when `may_be_unasked`, the one
    /// the run is stopped before.
    pub(crate) fn check_answer(
        &self,
        job: Option<&str>,
        value: &AnswerValue,
        may_be_unasked: bool,
    ) -> Result<(), RunError> {
        let thread = self.thread_of_job(job)?;
        match self.question_of(thread, may_be_unasked).as_ref() {
            Some(Pending::Ask {
                form, list_among, ..
            }) => {
                let is_picked = match value {
                    AnswerValue::Picks { list_windows } => list_windows
                        .iter()
                        .all(|pick| pick.resolve(list_among.as_deref()).is_some()),
                    _ => true,
                };
                if value.fits(*form) && is_picked {
                    Ok(())
                } else {
                    Err(RunError::WrongForm {
                        wanted: Machine::form_name(*form).to_string(),
                        hint: self.answer_hint(*form, list_among.as_ref().map(Vec::len), job),
                    })
                }
            }
            _ => Err(RunError::NotWaitingOnAnswer),
        }
    }

    /// The question a thread waits on, or, when `may_be_unasked`, the one it is stopped before and
    /// that has not been put to its agent.
    pub(crate) fn question_of(&self, thread: usize, may_be_unasked: bool) -> Option<Pending> {
        match self.thread(thread)?.pending.as_ref() {
            Some(pending @ Pending::Ask { .. }) => Some(pending.clone()),
            Some(_) => None,
            None if may_be_unasked => self.ask_at_stop(thread),
            None => None,
        }
    }

    /// The question the run is stopped before in a thread, filled in, unanswered and not yet put to
    /// the agent: what the debugger may answer in its place.
    pub(crate) fn ask_at_stop(&self, thread: usize) -> Option<Pending> {
        let paused = self.state.debug.paused.as_ref()?;
        let entry = self.thread(thread)?;
        let frame = entry.list_stack.last()?;
        if paused.thread != thread
            || paused.frame != Some(frame.id)
            || paused.pc != Some(frame.pc)
            || entry.pending.is_some()
            || frame.ending.is_some()
        {
            return None;
        }
        let place = Place {
            function: frame.function,
            pc: frame.pc,
        };
        let Some(Op::Ask {
            form,
            question,
            options,
            among,
            on,
            ..
        }) = self.op_at(place)
        else {
            return None;
        };
        let mut probe = self.clone();
        probe.list_events.clear();
        probe
            .question_at(thread, form, &question, &options, &among, &on)
            .ok()
    }

    /// The thread running a job in a subagent, or the session's own agent's for none.
    pub(crate) fn thread_of_job(&self, job: Option<&str>) -> Result<usize, RunError> {
        let Some(job) = job else {
            return Ok(0);
        };
        self.state
            .map_jobs
            .get(job)
            .and_then(|entry| entry.thread)
            .ok_or_else(|| RunError::NoSuchJob {
                job: job.to_string(),
            })
    }

    fn end_subagent_turn(&mut self, turn: &SubagentTurn, shell: &mut dyn Shell) -> Reply {
        let agent_id = turn.agent_id.as_str();
        let named_job = turn.job.as_deref();
        let last_message = turn.last_message.as_str();
        let attached = self
            .state
            .map_jobs
            .values()
            .find(|job| job.agent_id.as_deref() == Some(agent_id))
            .map(|job| job.id.clone());
        let job_id = match attached {
            Some(job_id) => job_id,
            None => {
                let starting = named_job.and_then(|job_id| {
                    self.state
                        .map_jobs
                        .get(job_id)
                        .filter(|job| job.status == JobStatus::Starting && job.agent_id.is_none())
                });
                let Some(job_id) = starting.map(|job| job.id.clone()) else {
                    return Reply::default();
                };
                if let Some(job) = self.state.map_jobs.get_mut(&job_id) {
                    job.agent_id = Some(agent_id.to_string());
                    job.status = JobStatus::Running;
                }
                let thread = self.thread_of_job(Some(&job_id)).unwrap_or(0);
                self.emit(
                    thread,
                    EventBody::JobAttached {
                        job: job_id.clone(),
                        agent_id: agent_id.to_string(),
                    },
                );
                job_id
            }
        };
        let Ok(thread) = self.thread_of_job(Some(&job_id)) else {
            return Reply::default();
        };
        let text = self.end_turn(thread, shell);
        let is_done = self
            .state
            .map_jobs
            .get(&job_id)
            .is_some_and(|job| job.status.is_done());
        let has_frames = self
            .state
            .list_threads
            .get(thread)
            .is_some_and(|entry| !entry.list_stack.is_empty());
        let is_parked = self.due_at(thread).is_some();
        if text.is_none()
            && !is_done
            && has_frames
            && !is_parked
            && self.state.status != RunStatus::Paused
        {
            self.abandon_job(thread, &job_id);
        }
        let is_without_result = self.state.map_jobs.get(&job_id).is_some_and(|job| {
            job.status.is_done()
                && job.failure.is_none()
                && job.result.as_ref().is_none_or(|result| {
                    matches!(result, Constant::None) || *result == Constant::str("")
                })
        });
        if is_without_result && !last_message.is_empty() {
            let result = Constant::str(last_message);
            if let Some(job) = self.state.map_jobs.get_mut(&job_id) {
                job.result = Some(result.clone());
            }
            self.emit(
                thread,
                EventBody::JobResult {
                    job: job_id.clone(),
                    result,
                },
            );
        }
        Reply {
            text,
            thread,
            job: Some(job_id),
            ..Reply::default()
        }
    }

    fn abandon_job(&mut self, thread: usize, job_id: &str) {
        let error = "the subagent stopped before its task ended".to_string();
        let list_frames: Vec<u64> = self
            .state
            .list_threads
            .get_mut(thread)
            .map(|entry| {
                entry.pending = None;
                entry
                    .list_stack
                    .drain(..)
                    .rev()
                    .map(|frame| frame.id)
                    .collect()
            })
            .unwrap_or_default();
        for frame in list_frames {
            self.emit(
                thread,
                EventBody::FramePopped {
                    frame,
                    error: error.clone(),
                    result: None,
                    failure: Some(Failure::base(error.clone())),
                },
            );
        }
        let failure = Failure::base(error.clone());
        if let Some(job) = self.state.map_jobs.get_mut(job_id) {
            job.status = JobStatus::Done;
            job.error = error.clone();
            job.failure = Some(failure.clone());
        }
        self.emit(
            thread,
            EventBody::JobDone {
                job: job_id.to_string(),
                result: None,
                error,
                failure: Some(failure),
            },
        );
    }

    fn refresh_status(&mut self) {
        let Some(main) = self.state.list_threads.first() else {
            return;
        };
        let held_ms = match &main.pending {
            Some(Pending::Sleep { until_ms, .. }) => Some(*until_ms),
            _ => None,
        };
        let has_pending = main.pending.is_some();
        let has_work = !main.list_stack.is_empty() || !main.list_queue.is_empty();
        let due_ms = match &self.state.status {
            RunStatus::Paused | RunStatus::Failed { .. } | RunStatus::Stopped => return,
            _ => held_ms.or_else(|| self.due_at(0)),
        };
        self.state.status = match &self.state.status {
            _ if held_ms.is_some() || (!has_pending && due_ms.is_some()) => RunStatus::Sleeping {
                until_ms: due_ms.unwrap_or(self.now_ms),
            },
            _ if has_pending => RunStatus::Waiting,
            RunStatus::Done if !has_work => RunStatus::Done,
            _ => RunStatus::Running,
        };
    }

    /// Write an event of the run, where the thread's innermost frame is.
    pub(crate) fn emit(&mut self, thread: usize, body: EventBody) {
        self.state.seq += 1;
        let location = self.location_of(thread);
        let watched = match &body {
            EventBody::SlotWritten {
                name: Some(name),
                by,
                ..
            } if *by != WrittenBy::Debugger => Some(name.clone()),
            _ => None,
        };
        self.list_events.push(Event {
            seq: self.state.seq,
            at_ms: self.now_ms,
            thread,
            location,
            body,
        });
        if self.pause_at.is_some_and(|seq| self.state.seq >= seq) {
            self.is_halted = true;
        }
        if self.stop_at.is_some_and(|seq| self.state.seq >= seq) {
            self.is_stopped = true;
        }
        if let Some(name) = watched {
            self.note_watch(&name);
        }
    }

    fn location_of(&self, thread: usize) -> Option<Location> {
        let frame = self.state.list_threads.get(thread)?.list_stack.last()?;
        Some(Location {
            frame: frame.id,
            function: frame.function,
            pc: frame.pc,
            span: self
                .program
                .source_map
                .function(frame.function)
                .and_then(|map| map.span_of(frame.pc)),
            file: self.file_of(frame.function),
        })
    }

    /// The file a function is written in, as the program's sources name it.
    pub(crate) fn file_of(&self, function: FunctionId) -> Option<String> {
        self.program
            .function(function)
            .and_then(|entry| Machine::source_name(&self.program, entry.file))
    }

    /// The name of one of a program's sources, by its index; `None` for source from a string.
    pub fn source_name(program: &RunaBin, file: usize) -> Option<String> {
        program
            .list_sources
            .get(file)
            .and_then(|source| source.name.clone())
    }

    /// The index of the source a name names: the entry's for none; else the source of that name,
    /// the one source whose path ends in it (`diagnose.runa` for `optimize/diagnose.runa`), the
    /// source a longer path ends in (a client's absolute path of the file), or the file of the
    /// module of that name (`optimize.diagnose`).
    ///
    /// # Errors
    ///
    /// [`RunError::NoFile`] when it names no source, [`RunError::AmbiguousFile`] when its path
    /// ends more than one.
    pub fn source_index(program: &RunaBin, file: Option<&str>) -> Result<usize, RunError> {
        let Some(file) = file.map(str::trim).filter(|file| !file.is_empty()) else {
            return Ok(0);
        };
        let names = |list_indices: &[usize]| {
            list_indices
                .iter()
                .filter_map(|index| Machine::source_name(program, *index))
                .collect::<Vec<String>>()
                .join(", ")
        };
        let list_named: Vec<usize> = (0..program.list_sources.len())
            .filter(|index| Machine::source_name(program, *index).as_deref() == Some(file))
            .collect();
        if let [index] = list_named.as_slice() {
            return Ok(*index);
        }
        let ending = format!("/{}", file.trim_start_matches('/'));
        let list_ending: Vec<usize> = (0..program.list_sources.len())
            .filter(|index| {
                Machine::source_name(program, *index).is_some_and(|name| name.ends_with(&ending))
            })
            .collect();
        match list_ending.as_slice() {
            [index] => return Ok(*index),
            [] => {}
            _ => {
                return Err(RunError::AmbiguousFile {
                    file: file.to_string(),
                    files: names(&list_ending),
                });
            }
        }
        let within = (0..program.list_sources.len())
            .filter_map(|index| {
                Machine::source_name(program, index)
                    .filter(|name| file.ends_with(&format!("/{name}")))
                    .map(|name| (name.len(), index))
            })
            .max();
        if let Some((_, index)) = within {
            return Ok(index);
        }
        program
            .list_functions
            .iter()
            .find(|function| !function.module.is_empty() && function.module == file)
            .map(|function| function.file)
            .ok_or_else(|| RunError::NoFile {
                file: file.to_string(),
                files: names(&(0..program.list_sources.len()).collect::<Vec<usize>>()),
            })
    }

    /// Where a line is, as the agent and the user are told it: `line 12` in the entry, and
    /// `optimize/diagnose.runa line 12` in another file.
    pub fn place_text(program: &RunaBin, file: Option<&str>, line: usize) -> String {
        match file {
            Some(file) if Machine::source_name(program, 0).as_deref() != Some(file) => {
                format!("{file} line {line}")
            }
            _ => format!("line {line}"),
        }
    }

    /// The line an instruction was compiled from; 0 when the source map does not say.
    pub(crate) fn line_of(&self, place: Place) -> usize {
        self.program
            .source_map
            .function(place.function)
            .and_then(|map| map.span_of(place.pc))
            .map_or(0, |span| span.start.line)
    }

    /// The name a slot is read by just after the instruction at a place writes it, when it has one.
    pub(crate) fn name_of_slot(&self, place: Place, slot: Slot) -> Option<String> {
        let map = self.program.source_map.function(place.function)?;
        map.list_locals
            .iter()
            .filter(|local| {
                local.slot == slot && local.from.0 <= place.pc.0 + 1 && place.pc.0 < local.to.0
            })
            .max_by_key(|local| local.from)
            .map(|local| local.name.clone())
    }

    /// The instruction at a place, as a copy the run can hold while it changes itself.
    pub(crate) fn op_at(&self, place: Place) -> Option<Op> {
        self.program
            .function(place.function)
            .and_then(|entry| entry.instruction(place.pc))
            .map(|instruction| instruction.op.clone())
    }

    pub(crate) fn thread(&self, thread: usize) -> Option<&Thread> {
        self.state.list_threads.get(thread)
    }

    pub(crate) fn thread_mut(&mut self, thread: usize) -> Option<&mut Thread> {
        self.state.list_threads.get_mut(thread)
    }

    pub(crate) fn top(&self, thread: usize) -> Option<&Frame> {
        self.thread(thread)?.list_stack.last()
    }

    pub(crate) fn top_mut(&mut self, thread: usize) -> Option<&mut Frame> {
        self.thread_mut(thread)?.list_stack.last_mut()
    }

    /// The jobs of a list that are not done.
    pub(crate) fn unfinished(&self, list_jobs: &[String]) -> Vec<String> {
        list_jobs
            .iter()
            .filter(|job_id| {
                self.state
                    .map_jobs
                    .get(job_id.as_str())
                    .is_none_or(|job| !job.status.is_done())
            })
            .cloned()
            .collect()
    }

    pub(crate) fn pause(&mut self, thread: usize, reason: PauseReason) {
        self.state.status = RunStatus::Paused;
        let at = self.location_of(thread);
        self.state.debug.paused = Some(crate::debug::PausedAt {
            thread,
            frame: at.as_ref().map(|location| location.frame),
            function: at.as_ref().map(|location| location.function),
            pc: at.as_ref().map(|location| location.pc),
            file: at.as_ref().and_then(|location| location.file.clone()),
            line: at
                .as_ref()
                .map(|location| {
                    self.line_of(Place {
                        function: location.function,
                        pc: location.pc,
                    })
                })
                .unwrap_or(0),
            reason: reason.clone(),
        });
        self.emit(thread, EventBody::Paused { reason });
    }

    pub(crate) fn answered_by_debugger(value: AnswerValue, why: &str) -> GivenAnswer {
        GivenAnswer {
            value,
            why: why.to_string(),
            by: AnsweredBy::Debugger,
        }
    }
}
