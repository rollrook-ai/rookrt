use crate::cli::{
    AgentContextArgs, AnswerArgs, Cli, Command, ContextArgs, DebugArgs, ForkArgs, ModeArg,
    RunCommand, StartArgs, Target, Verdict,
};
use crate::hook::Hook;
use runa_bin::{AskForm, Event as HandlerEvent, RunaBin};
use runa_rt_core::{
    AgentQuery, AnswerValue, AnsweredBy, BreakTarget, DataFlow, DebugCommand, Env, FlowError,
    ForkChange, ForkRequest, GivenAnswer, Input, Machine, Mode, Point, Replay, Reply, RunDiff,
    RunError, RunOptions, RunStatus, RunStore, StoreError, SystemShell, Typed, WindowPick,
};
use runa_rt_debug::{DebugServer, DebugSession, Message, RunTarget, ServeError};
use serde_json::json;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The command line's hold on the state directory.
pub struct App {
    store: RunStore,
}

/// Why a command failed.
#[derive(Debug, thiserror::Error)]
pub enum CliError {
    /// The store failed.
    #[error("{0}")]
    Store(#[from] StoreError),
    /// The run refused the input.
    #[error("{0}")]
    Run(#[from] RunError),
    /// The data flow could not be read.
    #[error("{0}")]
    Flow(#[from] FlowError),
    /// A file could not be read.
    #[error("{path}: {source}")]
    Read {
        /// The file.
        path: PathBuf,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// A program does not read.
    #[error("{path}: {source}")]
    Program {
        /// The file.
        path: PathBuf,
        /// Why.
        #[source]
        source: runa_bin::RunaBinError,
    },
    /// The debug server could not serve.
    #[error("{0}")]
    Serve(#[from] ServeError),
    /// The command's arguments do not fit.
    #[error("{0}")]
    Usage(String),
}

impl App {
    /// The environment variable naming the state directory.
    pub const APP_STATE_ENV: &'static str = "RUNA_RT_STATE_DIR";
    /// The environment variables that start a run under the debugger when set to `debug`.
    pub const APP_MODE_ENVS: [&'static str; 2] = ["RUNA_RT_MODE", "ROOK_CAW_MODE"];
    /// The environment variable that, set to `0`, `false` or `no`, starts a debugged run without
    /// stopping it at entry.
    pub const APP_STOP_ON_ENTRY_ENV: &'static str = "RUNA_RT_STOP_ON_ENTRY";
    /// The values of that variable that turn the stop at entry off.
    pub const APP_OFF_VALUES: [&'static str; 3] = ["0", "false", "no"];
    /// The environment variable holding a run's arguments, as `--args` does, when it is not given.
    pub const APP_ARGS_ENV: &'static str = "RUNA_RT_ARGS";
    /// The environment variable holding a run's prompt, as `--prompt` does, when it is not given.
    pub const APP_PROMPT_ENV: &'static str = "RUNA_RT_PROMPT";
    /// What `--prompt-file` names to read the prompt from standard input.
    pub const APP_STDIN_PATH: &'static str = "-";
    /// The log a hook's failures are written to, in the state directory.
    pub const APP_LOG_FILE: &'static str = "runa-rt.log";
    /// The environment variable naming the session a command acts on, before the pane's.
    pub const APP_SESSION_ENV: &'static str = "RUNA_RT_SESSION";
    /// The environment variable naming the agent a caller outside tmux speaks for, as RollRook's
    /// own agents do.
    pub const APP_AGENT_ENV: &'static str = "ROOK_AGENT_ID";
    /// The directory, in the state directory, naming the session each tmux pane runs last.
    pub const APP_PANES_DIR: &'static str = "panes";
    /// How often a process waiting on a run's clock looks at the run, to see it stopped.
    pub const APP_CLOCK_POLL: Duration = Duration::from_millis(250);
    /// The most `runa-rt wait` waits before it returns, so the agent's command does not time out.
    pub const APP_WAIT_MAX_SECONDS: u64 = Machine::MACHINE_WAIT_MAX_MINUTES * 60;
    /// What `runa-rt wait` says when the time has come.
    pub const APP_WAIT_DONE: &'static str =
        "The time has come. End your turn now; rook moves the cookbook on.";
    /// What `runa-rt wait` says when it has waited as long as it may and the time has not come.
    pub const APP_WAIT_AGAIN: &'static str =
        "Still waiting. End your turn now; rook hands you the wait again.";
    /// What `runa-rt wait` says when the cookbook no longer waits on the clock for this agent.
    pub const APP_WAIT_NOTHING: &'static str =
        "The cookbook is not waiting on the clock for you now. End your turn.";
    /// What `runa-rt answer` says once it has recorded an answer.
    pub const APP_ANSWERED: &'static str =
        "Answer recorded. End your turn; rook moves the cookbook on.";

    /// The app over the state directory a command line names, or the default one.
    pub fn new(state_dir: Option<PathBuf>) -> App {
        let root = state_dir
            .or_else(|| std::env::var_os(App::APP_STATE_ENV).map(PathBuf::from))
            .or_else(|| {
                std::env::var_os("XDG_STATE_HOME").map(|dir| PathBuf::from(dir).join("runa-rt"))
            })
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| PathBuf::from(home).join(".local/state/runa-rt"))
            })
            .unwrap_or_else(|| PathBuf::from(".runa-rt"));
        App {
            store: RunStore::new(&root),
        }
    }

    /// The store.
    pub fn store(&self) -> &RunStore {
        &self.store
    }

    /// Carry out a command.
    ///
    /// # Returns
    ///
    /// What to print on stdout.
    ///
    /// # Errors
    ///
    /// A [`CliError`] for the command to report on stderr.
    pub fn run(&self, cli: Cli) -> Result<String, CliError> {
        match cli.command {
            Command::Run {
                command: RunCommand::Start(args),
            } => self.start(args),
            Command::Run {
                command: RunCommand::List,
            } => Ok(App::pretty(&json!({ "runs": self.store.list_runs()? }))),
            Command::Run {
                command: RunCommand::Stop { target },
            } => self.stop(&target),
            Command::Wait { target, job } => self.wait(&target, job.as_deref()),
            Command::Tick { target, job } => self.tick(&target, job),
            Command::Due => self.due(),
            Command::WakeMissed {
                target,
                due_ms,
                tries,
            } => self.wake_missed(&target, due_ms, tries),
            Command::Run {
                command: RunCommand::Params { program },
            } => {
                let program = App::read_program(&program)?;
                let task = program.start.map(|_| Machine::start_task_name(&program));
                let list_parameters: Vec<serde_json::Value> = program
                    .start
                    .and_then(|start| program.function(start.function))
                    .map(|function| {
                        function
                            .list_params
                            .iter()
                            .map(|param| {
                                json!({
                                    "name": param.name,
                                    "type": param.type_spec.as_ref().map(Typed::spec_text),
                                    "default": param.default.as_ref().map(Typed::repr),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(App::pretty(&json!({
                    "task": task,
                    "params": Machine::start_parameters(&program),
                    "parameters": list_parameters,
                })))
            }
            Command::Hook { harness, event } => {
                let hook = Hook::new(harness, event, Hook::read_payload());
                Ok(hook.handle(self).unwrap_or_else(|error| {
                    self.log(&format!("hook {} failed: {error}", harness.name()));
                    String::new()
                }))
            }
            Command::Answer(args) => self.answer(args),
            Command::Status { target, json } => self.status(&target, json),
            Command::Context(args) => self.context(&args),
            Command::AgentContext(args) => self.agent_context(args),
            Command::Fork(args) => self.fork(args),
            Command::Diff { run_a, run_b } => self.diff(&run_a, &run_b),
            Command::Events { target, after } => {
                let run_id = self.run_id(&target)?;
                let mut text = String::new();
                for event in self
                    .store
                    .events(&run_id)?
                    .iter()
                    .filter(|event| event.seq > after)
                {
                    text.push_str(&serde_json::to_string(event).unwrap_or_default());
                    text.push('\n');
                }
                Ok(text)
            }
            Command::Replay { target } => {
                let run_id = self.run_id(&target)?;
                let run = self.store.open(&run_id)?;
                let rebuilt = Replay::new(run.machine.program(), &run.list_log)
                    .rebuild()
                    .map_err(|source| StoreError::Replay {
                        run_id: run_id.clone(),
                        source,
                    })?;
                let is_same = rebuilt.state() == run.machine.state();
                Ok(App::pretty(&json!({
                    "run": run_id,
                    "seq": rebuilt.state().seq,
                    "matches_snapshot": is_same,
                })))
            }
            Command::DebugServe {
                target,
                socket,
                once,
            } => self.debug_serve(&target, socket, once),
            Command::DebugRequest { target, json } => self.debug_request(&target, &json),
            Command::Debug { target, command } => self.debug(&target, command),
        }
    }

    /// Apply an input to a run, with commands run in the project and the time now.
    ///
    /// # Errors
    ///
    /// [`CliError::Run`] when the run refuses it.
    pub fn apply(&self, machine: &mut Machine, input: Input) -> Result<Reply, CliError> {
        let mut shell = SystemShell::new();
        let mut env = Env {
            shell: &mut shell,
            now_ms: App::now_ms(),
        };
        Ok(machine.apply(input, &mut env)?)
    }

    fn start(&self, args: StartArgs) -> Result<String, CliError> {
        let program = App::read_program(&args.program)?;
        let map_args = App::run_arguments(&program, args.args)?;
        let prompt = App::run_prompt(args.prompt, args.prompt_file.as_deref())?;
        let is_debug_env = App::APP_MODE_ENVS
            .iter()
            .any(|name| std::env::var(name).is_ok_and(|value| value == "debug"));
        let mode = match args.mode {
            Some(ModeArg::Debug) => Mode::Debug,
            Some(ModeArg::Use) => Mode::Use,
            None if is_debug_env => Mode::Debug,
            None => Mode::Use,
        };
        let project = match args.project {
            Some(project) => project,
            None => std::env::current_dir().map_err(|source| CliError::Read {
                path: PathBuf::from("."),
                source,
            })?,
        };
        let cookbook = args.cookbook.unwrap_or_else(|| {
            args.program
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        let run_id = args.run_id.unwrap_or_else(|| {
            self.store
                .fresh_run_id(&format!("{}-{}", args.session, App::now_ms()))
        });
        let options = RunOptions {
            run_id: run_id.clone(),
            session_id: Some(args.session.clone()),
            cookbook,
            project: project.to_string_lossy().into_owned(),
            mode,
            harness: args.harness.map(|harness| harness.name().to_string()),
            model: args.model,
            fork: None,
            stops_on_entry: !args.no_stop_on_entry
                && !std::env::var(App::APP_STOP_ON_ENTRY_ENV)
                    .is_ok_and(|value| App::APP_OFF_VALUES.contains(&value.trim())),
            map_args,
            prompt,
        };
        let mut shell = SystemShell::new();
        let mut env = Env {
            shell: &mut shell,
            now_ms: App::now_ms(),
        };
        let machine = Machine::start(program, options, &mut env)?;
        drop(self.store.create(machine)?);
        self.note_pane(&args.session);
        Ok(App::pretty(
            &json!({ "run": run_id, "session": args.session }),
        ))
    }

    fn answer(&self, args: AnswerArgs) -> Result<String, CliError> {
        let run_id = self.run_id(&args.target)?;
        let mut run = self.store.open(&run_id)?;
        let form = run
            .machine
            .state()
            .list_threads
            .iter()
            .find(|thread| thread.job == args.job)
            .and_then(|thread| match &thread.pending {
                Some(runa_rt_core::Pending::Ask { form, .. }) => Some(*form),
                _ => None,
            });
        let is_window = matches!(form, Some(AskForm::Window | AskForm::Windows));
        let mut list_picks: Vec<WindowPick> = args
            .list_windows
            .iter()
            .map(|index| WindowPick {
                index: Some(*index),
                app: None,
                title: None,
            })
            .collect();
        list_picks.extend(
            args.list_apps
                .iter()
                .enumerate()
                .map(|(index, app)| WindowPick {
                    index: None,
                    app: Some(app.clone()),
                    title: args.list_titles.get(index).cloned(),
                }),
        );
        let value = match (args.verdict, args.none, args.text.or(args.choice)) {
            (Some(verdict), ..) => AnswerValue::Yes(verdict == Verdict::Yes),
            _ if !list_picks.is_empty() => AnswerValue::Picks {
                list_windows: list_picks,
            },
            (None, true, _) if is_window => AnswerValue::Picks {
                list_windows: Vec::new(),
            },
            (None, true, _) => AnswerValue::List(Vec::new()),
            (None, false, _) if !args.list_items.is_empty() => AnswerValue::List(args.list_items),
            (None, false, Some(text)) => AnswerValue::Text(text),
            (None, false, None) => {
                return Err(CliError::Usage(
                    "say yes or no, or give --item, --none, --text, --choice, --window or --app and --title"
                        .to_string(),
                ));
            }
        };
        self.apply(
            &mut run.machine,
            Input::Answer {
                job: args.job,
                answer: GivenAnswer {
                    value,
                    why: args.why,
                    by: AnsweredBy::Agent,
                },
            },
        )?;
        run.commit()?;
        Ok(format!("{}\n", App::APP_ANSWERED))
    }

    fn stop(&self, target: &Target) -> Result<String, CliError> {
        let run_id = self.run_id(target)?;
        let mut run = self.store.open(&run_id)?;
        self.apply(&mut run.machine, Input::Stop)?;
        run.commit()?;
        Ok(App::pretty(&json!({ "run": run_id, "status": "stopped" })))
    }

    fn tick(&self, target: &Target, job: Option<String>) -> Result<String, CliError> {
        let run_id = self.run_id(target)?;
        let mut run = self.store.open(&run_id)?;
        let thread = App::thread_of(run.machine.state(), job.as_deref())?;
        let is_due = run
            .machine
            .clock_at(thread)
            .is_some_and(|due_ms| due_ms <= App::now_ms());
        let mut reply = Reply::default();
        if is_due {
            reply = self.apply(&mut run.machine, Input::Tick { job: job.clone() })?;
            run.commit()?;
        }
        Ok(App::pretty(&json!({
            "run": run_id,
            "job": job,
            "text": reply.text,
            "warnings": reply.list_warnings,
            "due_ms": run.machine.clock_at(thread),
        })))
    }

    /// The runs whose session's own agent waits on the clock, read from their snapshots without their
    /// locks: each run its session still drives and whose status is sleeping, the soonest due first.
    fn due(&self) -> Result<String, CliError> {
        let mut list_due = Vec::new();
        for run_id in self.store.list_runs()? {
            let Some(state) = self.store.peek_state(&run_id) else {
                continue;
            };
            let RunStatus::Sleeping { until_ms } = state.status else {
                continue;
            };
            let Some(session_id) = state.session_id else {
                continue;
            };
            if self.store.run_of_session(&session_id)?.as_deref() != Some(run_id.as_str()) {
                continue;
            }
            list_due.push(json!({ "run": run_id, "session": session_id, "due_ms": until_ms }));
        }
        list_due.sort_by_key(|entry| entry["due_ms"].as_u64());
        Ok(App::pretty(&json!(list_due)))
    }

    fn wake_missed(&self, target: &Target, due_ms: u64, tries: u32) -> Result<String, CliError> {
        let run_id = self.run_id(target)?;
        let mut run = self.store.open(&run_id)?;
        self.apply(&mut run.machine, Input::WakeMissed { due_ms, tries })?;
        run.commit()?;
        Ok(App::pretty(
            &json!({ "run": run_id, "due_ms": due_ms, "tries": tries }),
        ))
    }

    fn wait(&self, target: &Target, job: Option<&str>) -> Result<String, CliError> {
        let run_id = self.run_id(target)?;
        let session_id = self
            .store
            .peek_state(&run_id)
            .and_then(|state| state.session_id);
        let deadline = Instant::now() + Duration::from_secs(App::APP_WAIT_MAX_SECONDS);
        loop {
            let held_ms = self.store.peek_state(&run_id).and_then(|state| {
                state
                    .list_threads
                    .iter()
                    .find(|thread| thread.job.as_deref() == job)
                    .and_then(|thread| match thread.pending {
                        Some(runa_rt_core::Pending::Sleep { until_ms, .. }) => Some(until_ms),
                        _ => None,
                    })
            });
            let Some(until_ms) = held_ms else {
                return Ok(format!("{}\n", App::APP_WAIT_NOTHING));
            };
            if until_ms <= App::now_ms() {
                return Ok(format!("{}\n", App::APP_WAIT_DONE));
            }
            if Instant::now() >= deadline {
                return Ok(format!("{}\n", App::APP_WAIT_AGAIN));
            }
            if !self.is_still_driven(&run_id, session_id.as_deref()) {
                return Ok(format!("{}\n", App::APP_WAIT_NOTHING));
            }
            std::thread::sleep(App::APP_CLOCK_POLL.min(App::until(until_ms)));
        }
    }

    /// Wait for the clock to reach a time, looking at the run as it waits: give up when the run is
    /// stopped, paused, fails or is done, or its session drives another run now.
    ///
    /// # Returns
    ///
    /// Whether the time came with the run still waiting on it.
    pub fn wait_for_clock(&self, run_id: &str, session_id: Option<&str>, due_ms: u64) -> bool {
        loop {
            if due_ms <= App::now_ms() {
                return true;
            }
            if !self.is_still_driven(run_id, session_id) {
                return false;
            }
            std::thread::sleep(App::APP_CLOCK_POLL.min(App::until(due_ms)));
        }
    }

    /// Whether a run is still one its session drives and may still go on: not stopped, paused,
    /// failed or done.
    fn is_still_driven(&self, run_id: &str, session_id: Option<&str>) -> bool {
        let is_running = self.store.peek_state(run_id).is_some_and(|state| {
            !matches!(
                state.status,
                RunStatus::Stopped | RunStatus::Paused | RunStatus::Failed { .. } | RunStatus::Done
            )
        });
        let is_driven = session_id.is_none_or(|session_id| {
            self.store
                .run_of_session(session_id)
                .ok()
                .flatten()
                .is_some_and(|driven| driven == run_id)
        });
        is_running && is_driven
    }

    /// The thread a job runs in, or the session's own agent's for none.
    fn thread_of(state: &runa_rt_core::RunState, job: Option<&str>) -> Result<usize, CliError> {
        let Some(job) = job else {
            return Ok(0);
        };
        state
            .list_threads
            .iter()
            .find(|thread| thread.job.as_deref() == Some(job))
            .map(|thread| thread.id)
            .ok_or_else(|| {
                CliError::Run(RunError::NoSuchJob {
                    job: job.to_string(),
                })
            })
    }

    /// How long until a time, from now.
    fn until(at_ms: u64) -> Duration {
        Duration::from_millis(at_ms.saturating_sub(App::now_ms()))
    }

    fn status(&self, target: &Target, is_json: bool) -> Result<String, CliError> {
        let run_id = self.run_id(target)?;
        let run = self.store.open(&run_id)?;
        let inspection = run.machine.inspect(&run.list_log);
        if is_json {
            return Ok(App::pretty(&json!(inspection)));
        }
        let mode = match inspection.mode {
            Mode::Use => "use",
            Mode::Debug => "debug",
        };
        let status = serde_json::to_value(&inspection.status)
            .ok()
            .and_then(|value| value["status"].as_str().map(str::to_string))
            .unwrap_or_default();
        let mut text = format!(
            "run {run_id}, cookbook {}, {mode} mode, {status}\n",
            inspection.cookbook
        );
        let prompt = match inspection.prompt.as_deref() {
            None => "waiting for the session's first prompt".to_string(),
            Some("") => "none".to_string(),
            Some(prompt) => format!("{prompt:?}"),
        };
        text.push_str(&format!("  prompt: {prompt}\n"));
        for thread in &inspection.list_threads {
            if let Some(job) = &thread.job {
                text.push_str(&format!("  job {job}:\n"));
            }
            let program = run.machine.program();
            for frame in &thread.list_frames {
                let place = Machine::place_text(program, frame.file.as_deref(), frame.line);
                text.push_str(&format!("  {:<24} at {place}\n", frame.name));
            }
            if let Some(pending) = &thread.pending {
                let (kind, line, file) = match pending {
                    runa_rt_core::Pending::Step { line, file, .. } => ("a step", line, file),
                    runa_rt_core::Pending::Ask { line, file, .. } => ("an answer", line, file),
                    runa_rt_core::Pending::Wait { line, file, .. } => ("jobs", line, file),
                    runa_rt_core::Pending::Sleep { line, file, .. } => ("the clock", line, file),
                };
                let place = Machine::place_text(program, file.as_deref(), *line);
                text.push_str(&format!("  waiting on {kind} at {place}\n"));
            }
        }
        if let runa_rt_core::RunStatus::Sleeping { until_ms } = inspection.status {
            text.push_str(&format!(
                "  sleeping until {} UTC\n",
                Machine::clock_text(until_ms)
            ));
        }
        for timer in &inspection.list_timers {
            let program = run.machine.program();
            let place = Machine::place_text(program, timer.file.as_deref(), timer.line);
            let how = match timer.every_ms {
                Some(every_ms) => format!("every {}", Machine::span_text(every_ms)),
                None => "once".to_string(),
            };
            let when = match timer.status {
                runa_rt_core::TimerStatus::Pending => {
                    format!("next at {} UTC", Machine::clock_text(timer.due_ms))
                }
                runa_rt_core::TimerStatus::Done => "run out".to_string(),
                runa_rt_core::TimerStatus::Cancelled => "cancelled".to_string(),
            };
            text.push_str(&format!(
                "  timer {} runs {} {how}, set at {place}, {when}\n",
                timer.id, timer.name
            ));
        }
        Ok(text)
    }

    fn context(&self, args: &ContextArgs) -> Result<String, CliError> {
        let run_id = self.run_id(&args.target)?;
        let program = self.store.program(&run_id)?;
        let list_events = self.store.events(&run_id)?;
        let point = match (args.seq, args.at.as_deref()) {
            (Some(seq), _) => Point::Seq { seq },
            (None, Some(at)) => App::point_at(&program, at)?,
            (None, None) => Point::End,
        };
        let context = DataFlow::new(&program, &list_events).context_at(point)?;
        Ok(App::pretty(&json!(context)))
    }

    fn agent_context(&self, args: AgentContextArgs) -> Result<String, CliError> {
        let run_id = self.run_id(&args.point.target)?;
        let program = self.store.program(&run_id)?;
        let list_events = self.store.events(&run_id)?;
        let point = match (args.point.seq, args.point.at.as_deref()) {
            (Some(seq), _) => Point::Seq { seq },
            (None, Some(at)) => App::point_at(&program, at)?,
            (None, None) => Point::End,
        };
        let body = DataFlow::new(&program, &list_events).agent_context(
            &AgentQuery {
                point,
                job: args.job,
                limit: args.limit,
            },
            self.store.agent_record(&run_id).as_ref(),
        )?;
        Ok(App::pretty(&json!(body)))
    }

    fn fork(&self, args: ForkArgs) -> Result<String, CliError> {
        let change = match (args.answer, args.set) {
            (Some(answer), _) => ForkChange::Answer {
                value: App::json_or_text(&answer),
                why: args.why,
            },
            (None, Some(set)) => {
                let Some((name, value)) = set.split_once('=') else {
                    return Err(CliError::Usage("--set takes NAME=VALUE".to_string()));
                };
                ForkChange::Variable {
                    name: name.to_string(),
                    value: value.to_string(),
                    job: args.job,
                }
            }
            (None, None) => ForkChange::Nothing,
        };
        let program = self.store.program(&args.run)?;
        let list_events = self.store.events(&args.run)?;
        let run_id = args
            .run_id
            .unwrap_or_else(|| self.store.fresh_run_id(&format!("{}-fork", args.run)));
        let mut shell = SystemShell::new();
        let mut env = Env {
            shell: &mut shell,
            now_ms: App::now_ms(),
        };
        let forked = DataFlow::new(&program, &list_events).fork(
            &ForkRequest {
                run_id: run_id.clone(),
                session_id: args.session.clone(),
                at_seq: args.seq,
                change,
            },
            &mut env,
        )?;
        drop(self.store.create(forked.machine)?);
        Ok(App::pretty(&json!({
            "run": run_id,
            "parent": args.run,
            "session": args.session,
            "instruction": forked.reply.text.unwrap_or_default(),
        })))
    }

    fn diff(&self, run_a: &str, run_b: &str) -> Result<String, CliError> {
        let program_a = self.store.program(run_a)?;
        let program_b = self.store.program(run_b)?;
        let list_a = self.store.events(run_a)?;
        let list_b = self.store.events(run_b)?;
        let diff = RunDiff::between(
            &DataFlow::new(&program_a, &list_a),
            &DataFlow::new(&program_b, &list_b),
        )?;
        Ok(App::pretty(&json!(diff)))
    }

    fn debug(&self, target: &Target, command: DebugArgs) -> Result<String, CliError> {
        let run_id = self.run_id(target)?;
        let mut run = self.store.open(&run_id)?;
        let shown = match &command {
            DebugArgs::Inspect => Some(json!({ "state": run.machine.inspect(&run.list_log) })),
            DebugArgs::Info => Some(json!({
                "breakpoints": run.machine.state().debug.list_breakpoints,
            })),
            DebugArgs::Backtrace { job } => Some(json!({
                "frames": run.machine.backtrace(job.as_deref())?,
            })),
            DebugArgs::Print { name, job } => Some(json!({
                "name": name,
                "value": run.machine.print(name, job.as_deref())?,
            })),
            _ => None,
        };
        if let Some(shown) = shown {
            return Ok(App::pretty(&shown));
        }
        let debug_command = App::debug_command(command)?;
        let reply = self.apply(
            &mut run.machine,
            Input::Debug {
                command: debug_command,
            },
        )?;
        run.commit()?;
        Ok(App::pretty(&json!({
            "state": run.machine.inspect(&run.list_log),
            "instruction": reply.text.unwrap_or_default(),
            "thread": reply.thread,
            "job": reply.job,
        })))
    }

    fn debug_command(command: DebugArgs) -> Result<DebugCommand, CliError> {
        Ok(match command {
            DebugArgs::Break { list_words } => DebugCommand::Break {
                target: App::break_target(&list_words)?,
            },
            DebugArgs::Watch { name } => DebugCommand::Break {
                target: BreakTarget::Watch { name },
            },
            DebugArgs::Delete { id } => DebugCommand::Delete { id },
            DebugArgs::Clear { place } => {
                let (file, line) = App::line_place(&place)?;
                DebugCommand::Clear { line, file }
            }
            DebugArgs::Step => DebugCommand::Step,
            DebugArgs::Next => DebugCommand::Next,
            DebugArgs::Finish => DebugCommand::Finish,
            DebugArgs::Continue => DebugCommand::Continue,
            DebugArgs::Pause => DebugCommand::Pause,
            DebugArgs::Set { name, value, job } => DebugCommand::Assign { name, value, job },
            DebugArgs::Answer { value, why, job } => DebugCommand::Answer {
                value: App::json_or_text(&value),
                why,
                job,
            },
            DebugArgs::Prompt { prompt } => DebugCommand::Prompt { prompt },
            DebugArgs::Inspect
            | DebugArgs::Info
            | DebugArgs::Backtrace { .. }
            | DebugArgs::Print { .. } => {
                return Err(CliError::Usage("that command changes nothing".to_string()));
            }
        })
    }

    fn break_target(list_words: &[String]) -> Result<BreakTarget, CliError> {
        let words: Vec<&str> = list_words.iter().map(String::as_str).collect();
        match words.as_slice() {
            ["ask"] => Ok(BreakTarget::Ask),
            [place] => App::line_place(place)
                .map(|(file, line)| BreakTarget::Line { line, file })
                .map_err(|_| CliError::Usage(format!("not a line, FILE:LINE, ask or on: {place}"))),
            ["on", event, rest @ ..] => {
                let event = match *event {
                    "start" => HandlerEvent::Start,
                    "edit" => HandlerEvent::Edit,
                    "command" => HandlerEvent::Command,
                    "prompt" => HandlerEvent::Prompt,
                    "idle" => HandlerEvent::Idle,
                    other => return Err(CliError::Usage(format!("no event {other}"))),
                };
                Ok(BreakTarget::Event {
                    event,
                    pattern: rest.first().map(|pattern| (*pattern).to_string()),
                })
            }
            _ => Err(CliError::Usage(
                "break takes LINE, FILE:LINE, ask, or on EVENT [PATTERN]".to_string(),
            )),
        }
    }

    /// A line as a breakpoint names it: `LINE` in the entry, or `FILE:LINE`.
    fn line_place(place: &str) -> Result<(Option<String>, usize), CliError> {
        let bad = || CliError::Usage(format!("not a line or FILE:LINE: {place}"));
        match place.rsplit_once(':') {
            Some((file, line)) if !file.is_empty() => line
                .parse::<usize>()
                .map(|line| (Some(file.to_string()), line))
                .map_err(|_| bad()),
            _ => place
                .parse::<usize>()
                .map(|line| (None, line))
                .map_err(|_| bad()),
        }
    }

    fn point_at(program: &RunaBin, at: &str) -> Result<Point, CliError> {
        DebugSession::point_at(program, at).map_err(|error| CliError::Usage(error.to_string()))
    }

    fn debug_target(&self, target: &Target) -> Result<RunTarget, CliError> {
        let run_id = self.run_id(target)?;
        Ok(match &target.session {
            Some(session_id) if target.run.is_none() => RunTarget::Session(session_id.clone()),
            _ => RunTarget::Run(run_id),
        })
    }

    fn debug_serve(
        &self,
        target: &Target,
        socket: Option<PathBuf>,
        is_once: bool,
    ) -> Result<String, CliError> {
        let run_id = self.run_id(target)?;
        let session = DebugSession::new(self.store.clone(), self.debug_target(target)?);
        let path = socket.unwrap_or_else(|| DebugServer::socket_path(&self.store, &run_id));
        let server = DebugServer::bind(session, &path)?;
        let listening = json!({ "socket": server.path(), "run": run_id });
        let mut stdout = std::io::stdout();
        // The line tells whoever started the server where it listens; with no one reading, it is lost.
        let _ = writeln!(stdout, "{listening}").and_then(|()| stdout.flush());
        server.serve(is_once)?;
        Ok(String::new())
    }

    fn debug_request(&self, target: &Target, text: &str) -> Result<String, CliError> {
        let request = match serde_json::from_str::<Message>(text) {
            Ok(Message::Request(request)) => request,
            Ok(Message::Response(_) | Message::Event(_)) => {
                return Err(CliError::Usage("--json takes a request".to_string()));
            }
            Err(error) => return Err(CliError::Usage(format!("--json is not a request: {error}"))),
        };
        let session = DebugSession::new(self.store.clone(), self.debug_target(target)?);
        let mut exchange = session.handle(&request);
        exchange.response.seq = 1;
        for (index, event) in exchange.list_events.iter_mut().enumerate() {
            event.seq = u64::try_from(index).unwrap_or(u64::MAX) + 2;
        }
        Ok(App::pretty(&json!(exchange)))
    }

    fn run_id(&self, target: &Target) -> Result<String, CliError> {
        match (&target.run, &target.session) {
            (Some(run_id), _) => Ok(run_id.clone()),
            (None, Some(session_id)) => self.store.run_of_session(session_id)?.ok_or_else(|| {
                CliError::Usage(format!(
                    "session {session_id} runs no cookbook program here"
                ))
            }),
            (None, None) => {
                let session_id = self.session_here().ok_or_else(|| {
                    CliError::Usage(
                        "no session runs in this pane; name the run with --session or --run"
                            .to_string(),
                    )
                })?;
                self.run_id(&Target {
                    session: Some(session_id),
                    run: None,
                })
            }
        }
    }

    /// Note the session as the one the calling process's tmux pane runs, so that `runa-rt answer`
    /// run from that pane finds it; nothing outside tmux.
    pub fn note_pane(&self, session_id: &str) {
        let Some(path) = self.pane_path() else {
            return;
        };
        let is_noted = std::fs::read_to_string(&path).is_ok_and(|text| text.trim() == session_id);
        if is_noted {
            return;
        }
        let is_written = path
            .parent()
            .is_some_and(|dir| std::fs::create_dir_all(dir).is_ok())
            && std::fs::write(&path, format!("{session_id}\n")).is_ok();
        if !is_written {
            self.log(&format!("could not note the pane of session {session_id}"));
        }
    }

    /// The session a command run here acts on: `RUNA_RT_SESSION`, else the one the hooks last saw in
    /// this tmux pane, else the agent `ROOK_AGENT_ID` names.
    fn session_here(&self) -> Option<String> {
        let named = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        named(App::APP_SESSION_ENV)
            .or_else(|| {
                let path = self.pane_path()?;
                let text = std::fs::read_to_string(path).ok()?;
                Some(text.trim().to_string()).filter(|session_id| !session_id.is_empty())
            })
            .or_else(|| named(App::APP_AGENT_ENV))
    }

    /// The file naming the session of the calling process's tmux pane, from `TMUX` (its socket
    /// first) and `TMUX_PANE`; `None` outside tmux.
    fn pane_path(&self) -> Option<PathBuf> {
        let tmux = std::env::var("TMUX").ok()?;
        let pane = std::env::var("TMUX_PANE").ok()?;
        let socket = tmux.split(',').next().unwrap_or_default();
        if socket.is_empty() || pane.is_empty() {
            return None;
        }
        Some(
            self.store
                .root()
                .join(App::APP_PANES_DIR)
                .join(RunStore::key_of(&format!("{socket}{pane}"))),
        )
    }

    /// The run's arguments from `--args`, else from `RUNA_RT_ARGS`; none when neither is given.
    fn run_arguments(
        program: &RunaBin,
        args_json: Option<String>,
    ) -> Result<BTreeMap<String, String>, CliError> {
        let Some(text) = args_json.or_else(|| {
            std::env::var(App::APP_ARGS_ENV)
                .ok()
                .filter(|value| !value.trim().is_empty())
        }) else {
            return Ok(BTreeMap::new());
        };
        let value: serde_json::Value = serde_json::from_str(&text).map_err(|error| {
            CliError::Usage(format!(
                "the run's arguments are not JSON ({error}); give an object mapping each parameter to its value"
            ))
        })?;
        let Some(map_json) = value.as_object() else {
            return Err(CliError::Usage(
                "the run's arguments are an object mapping each parameter to its value".to_string(),
            ));
        };
        let map_args = Machine::arguments_from_json(map_json);
        Machine::start_arguments(program, &map_args)?;
        Ok(map_args)
    }

    /// The run's prompt from `--prompt`, else the file `--prompt-file` names (standard input for
    /// `-`), else `RUNA_RT_PROMPT`; none when none is given, and the run takes the session's first
    /// prompt.
    fn run_prompt(prompt: Option<String>, file: Option<&Path>) -> Result<Option<String>, CliError> {
        if prompt.is_some() {
            return Ok(prompt);
        }
        let Some(file) = file else {
            return Ok(std::env::var(App::APP_PROMPT_ENV).ok());
        };
        let text = if file == Path::new(App::APP_STDIN_PATH) {
            let mut text = String::new();
            std::io::stdin()
                .read_to_string(&mut text)
                .map_err(|source| CliError::Read {
                    path: file.to_path_buf(),
                    source,
                })?;
            text
        } else {
            std::fs::read_to_string(file).map_err(|source| CliError::Read {
                path: file.to_path_buf(),
                source,
            })?
        };
        Ok(Some(text))
    }

    fn read_program(path: &Path) -> Result<RunaBin, CliError> {
        let text = std::fs::read_to_string(path).map_err(|source| CliError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        RunaBin::from_json(&text).map_err(|source| CliError::Program {
            path: path.to_path_buf(),
            source,
        })
    }

    fn json_or_text(text: &str) -> serde_json::Value {
        serde_json::from_str(text).unwrap_or_else(|_| json!(text))
    }

    fn pretty(value: &serde_json::Value) -> String {
        format!(
            "{}\n",
            serde_json::to_string_pretty(value).unwrap_or_default()
        )
    }

    /// Write a line to the state directory's log, for what a hook cannot tell the agent.
    pub fn log(&self, message: &str) {
        let path = self.store.root().join(App::APP_LOG_FILE);
        if std::fs::create_dir_all(self.store.root()).is_err() {
            return;
        }
        let opened = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path);
        if let Ok(mut file) = opened {
            // A log line that cannot be written is lost; the hook still answers the agent.
            let _ = writeln!(file, "{} {message}", App::now_ms());
        }
    }

    /// The time now, in milliseconds since the Unix epoch.
    pub fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0)
    }
}
