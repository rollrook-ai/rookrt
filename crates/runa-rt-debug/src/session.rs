use crate::event_map::EventMapper;
use crate::listing::Listing;
use crate::protocol::{
    AddBreakpointArguments, AgentAskArguments, AgentContextArguments, AnswerArguments, AnswerBody,
    AttachArguments, Breakpoint, BreakpointListBody, BreakpointsBody, Capabilities, Command,
    ContextArguments, DataBreakpointInfoArguments, DataBreakpointInfoBody, DiffArguments,
    EvaluateArguments, EvaluateBody, EventMessage, EventName, EventsArguments, EventsBody,
    Exchange, ForkArguments, ForkBody, InspectBody, Instruction, RemoveBreakpointArguments,
    Request, Response, ResumeBody, Scope, ScopesArguments, ScopesBody, SetBreakpointsArguments,
    SetDataBreakpointsArguments, SetExceptionBreakpointsArguments, SetPromptArguments,
    SetPromptBody, SetVariableArguments, SetVariableBody, Source, SourceArguments, SourceBody,
    StackFrame, StackTraceArguments, StackTraceBody, Thread, ThreadArguments, ThreadsBody,
    Variable, VariablesArguments, VariablesBody,
};
use crate::reference::{Reference, ScopeKind, ScopeRef};
use runa_bin::{Event as HandlerEvent, FunctionId, GlobalValue, InstructionId, RunaBin};
use runa_rt_core::{
    AgentAsk, AgentContext, AgentQuery, AskError, BreakTarget, DataFlow, DebugCommand, Env,
    FlowError, ForkRequest, FrameView, Input, Machine, OpenRun, PauseReason, Place, Point, Reply,
    RunDiff, RunError, RunStatus, RunStore, StoreError, SystemShell, Value,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

/// The run a debug session serves: one run by its id, or whichever run a session drives now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunTarget {
    /// A run by its id.
    Run(String),
    /// The run a session drives, looked up for each request, so a fork given the session is served
    /// once it takes over.
    Session(String),
}

/// A debugger's hold on a run kept in a store: it carries out the protocol's requests on the run,
/// each under the run's lock, writing every change to the run's log as a debugger input, and gives
/// back the response and the protocol events of what the request wrote.
#[derive(Debug, Clone)]
pub struct DebugSession {
    store: RunStore,
    target: RunTarget,
}

/// Why a request was not carried out.
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    /// The store failed.
    #[error("{0}")]
    Store(#[from] StoreError),
    /// The run refused the input.
    #[error("{0}")]
    Run(#[from] RunError),
    /// The run's data flow could not be read.
    #[error("{0}")]
    Flow(#[from] FlowError),
    /// A copy of the agent could not be asked.
    #[error("{0}")]
    Ask(#[from] AskError),
    /// The request's arguments do not read.
    #[error("the arguments of {command} do not read: {source}")]
    Arguments {
        /// The command.
        command: String,
        /// Why.
        #[source]
        source: serde_json::Error,
    },
    /// The request is not one of the protocol's.
    #[error("not a request runa-rt takes: {command}")]
    UnknownCommand {
        /// The command.
        command: String,
    },
    /// A launch, which runa-rt does not do.
    #[error("runa-rt attaches to a run; start a debugged session with runa-gdb start")]
    Launch,
    /// The session drives no run here.
    #[error("session {session} runs no cookbook program here")]
    NoSession {
        /// The session.
        session: String,
    },
    /// No thread of that id.
    #[error("the run has no thread {thread_id}")]
    NoThread {
        /// The thread.
        thread_id: usize,
    },
    /// No frame of that id.
    #[error("the run has no frame {frame_id} now")]
    NoFrame {
        /// The frame.
        frame_id: u64,
    },
    /// No scope or variable of that reference.
    #[error("nothing has the reference {reference} now")]
    NoReference {
        /// The reference.
        reference: u64,
    },
    /// A variable set outside a thread's innermost frame, or outside a frame's own scopes.
    #[error("only a variable of a thread's innermost frame can be set, and {name} is not one")]
    NotSettable {
        /// The variable.
        name: String,
    },
    /// A point that does not read.
    #[error("a point is FUNCTION:PC or FUNCTION:PC#HIT, not {at}")]
    BadPoint {
        /// What was given.
        at: String,
    },
    /// A source reference that names none of the program's files.
    #[error("the program has no source of reference {reference}")]
    NoSource {
        /// The reference.
        reference: u64,
    },
    /// An event breakpoint's condition that does not read.
    #[error(
        "an event breakpoint is EVENT [PATTERN], EVENT one of start, edit, command, prompt, idle; not {condition:?}"
    )]
    BadEvent {
        /// What was given.
        condition: String,
    },
}

impl DebugSession {
    /// The reference the entry's source is read by; each file after it in the runa-bin's
    /// `sources` is read by one more.
    pub const SESSION_SOURCE_REFERENCE: u64 = 1;
    /// The media type of the program's source.
    pub const SESSION_SOURCE_MIME: &'static str = "text/x-runa";
    /// What watches stop on.
    pub const SESSION_WATCH_ACCESS: &'static str = "write";
    /// The name of the session's own agent's thread.
    pub const SESSION_AGENT_THREAD: &'static str = "agent";
    /// The name of the scope of a frame's agent.
    pub const SESSION_AGENT_SCOPE: &'static str = "Agent";
    /// The names of the `Agent` scope, in the order its references count them.
    pub const SESSION_AGENT_NAMES: [&'static str; 3] = ["model", "context", "memory"];

    /// A session serving a run kept in a store.
    pub fn new(store: RunStore, target: RunTarget) -> DebugSession {
        DebugSession { store, target }
    }

    /// The store the run is kept in.
    pub fn store(&self) -> &RunStore {
        &self.store
    }

    /// The run served now.
    ///
    /// # Errors
    ///
    /// [`SessionError::NoSession`] when the session drives no run, and [`SessionError::Store`] when
    /// the session's file cannot be read.
    pub fn run_id(&self) -> Result<String, SessionError> {
        match &self.target {
            RunTarget::Run(run_id) => Ok(run_id.clone()),
            RunTarget::Session(session) => {
                self.store
                    .run_of_session(session)?
                    .ok_or_else(|| SessionError::NoSession {
                        session: session.clone(),
                    })
            }
        }
    }

    /// Carry out one request.
    ///
    /// # Returns
    ///
    /// The response, numbered 0, and the events the request caused, numbered 0, for the transport
    /// to number; a request that fails gives a response with `success: false` and its reason.
    pub fn handle(&self, request: &Request) -> Exchange {
        match self.carry_out(request) {
            Ok(exchange) => exchange,
            Err(error) => Exchange {
                response: Response {
                    seq: 0,
                    request_seq: request.seq,
                    success: false,
                    command: request.command.clone(),
                    message: Some(error.to_string()),
                    body: Json::Null,
                },
                list_events: Vec::new(),
            },
        }
    }

    /// The protocol's events for what the run wrote after an event.
    ///
    /// # Errors
    ///
    /// [`SessionError`] when the run cannot be opened.
    pub fn events_after(&self, after_seq: u64) -> Result<EventsBody, SessionError> {
        let run = self.store.open(&self.run_id()?)?;
        let list_new: Vec<_> = run
            .list_log
            .iter()
            .filter(|event| event.seq > after_seq)
            .cloned()
            .collect();
        let mapper = EventMapper::new(run.machine.program(), &run.machine.state().map_jobs);
        Ok(EventsBody {
            list_events: mapper.map(&list_new),
            last_seq: run.list_log.last().map_or(0, |event| event.seq),
        })
    }

    /// The point a `FUNCTION:PC` or `FUNCTION:PC#HIT` names in a program, FUNCTION its id or name.
    ///
    /// # Errors
    ///
    /// [`SessionError::BadPoint`] when it does not read or names no function.
    pub fn point_at(program: &RunaBin, at: &str) -> Result<Point, SessionError> {
        let bad = || SessionError::BadPoint { at: at.to_string() };
        let (place, hit) = match at.split_once('#') {
            Some((place, hit)) => (place, hit.parse::<usize>().map_err(|_| bad())?),
            None => (at, 1),
        };
        let (function, pc) = place.rsplit_once(':').ok_or_else(bad)?;
        let function = match function.parse::<usize>() {
            Ok(index) => FunctionId(index),
            Err(_) => program
                .list_functions
                .iter()
                .find(|entry| entry.name == function)
                .map(|entry| entry.id)
                .ok_or_else(bad)?,
        };
        let pc = InstructionId(pc.parse::<usize>().map_err(|_| bad())?);
        Ok(Point::Place {
            place: Place { function, pc },
            hit,
        })
    }

    /// The event breakpoint a condition names: `EVENT` or `EVENT PATTERN`.
    ///
    /// # Errors
    ///
    /// [`SessionError::BadEvent`] when the event is not one a handler is set off by.
    pub fn event_target(condition: &str) -> Result<BreakTarget, SessionError> {
        let bad = || SessionError::BadEvent {
            condition: condition.to_string(),
        };
        let condition = condition.trim();
        let (event, pattern) = match condition.split_once(char::is_whitespace) {
            Some((event, pattern)) => (event, Some(pattern.trim().to_string())),
            None => (condition, None),
        };
        let event: HandlerEvent =
            serde_json::from_value(Json::String(event.to_string())).map_err(|_| bad())?;
        Ok(BreakTarget::Event {
            event,
            pattern: pattern.filter(|pattern| !pattern.is_empty()),
        })
    }

    fn carry_out(&self, request: &Request) -> Result<Exchange, SessionError> {
        let command =
            Command::named(&request.command).ok_or_else(|| SessionError::UnknownCommand {
                command: request.command.clone(),
            })?;
        match command {
            Command::Initialize => Ok(DebugSession::done(
                request,
                &Capabilities::runa_rt(),
                vec![EventMapper::message(
                    EventName::EVENT_INITIALIZED,
                    &Json::Null,
                )],
            )),
            Command::Attach => self.attach(request),
            Command::ConfigurationDone | Command::Disconnect => {
                self.run_id()?;
                Ok(DebugSession::done(request, &Json::Null, Vec::new()))
            }
            Command::Launch => Err(SessionError::Launch),
            Command::Threads => self.threads(request),
            Command::StackTrace => self.stack_trace(request),
            Command::Scopes => self.scopes(request),
            Command::Variables => self.variables(request),
            Command::Source => self.source(request),
            Command::SetBreakpoints => self.set_breakpoints(request),
            Command::SetExceptionBreakpoints => self.set_exception_breakpoints(request),
            Command::DataBreakpointInfo => {
                let arguments: DataBreakpointInfoArguments = DebugSession::arguments(request)?;
                let body = DataBreakpointInfoBody {
                    data_id: Some(arguments.name.clone()),
                    description: format!("writes of {}", arguments.name),
                    list_access_types: vec![DebugSession::SESSION_WATCH_ACCESS.to_string()],
                    can_persist: false,
                };
                Ok(DebugSession::done(request, &body, Vec::new()))
            }
            Command::SetDataBreakpoints => self.set_data_breakpoints(request),
            Command::Continue | Command::Next | Command::StepIn | Command::StepOut => {
                self.resume(request, command)
            }
            Command::Pause => {
                let _: ThreadArguments = DebugSession::arguments(request)?;
                self.change(request, |_, run| {
                    DebugSession::apply(&mut run.machine, DebugCommand::Pause)?;
                    Ok(Json::Null)
                })
            }
            Command::SetVariable => self.set_variable(request),
            Command::Evaluate => self.evaluate(request),
            Command::Inspect => self.inspect(request),
            Command::Breakpoints => {
                let run = self.store.open(&self.run_id()?)?;
                let body = DebugSession::breakpoint_list(&run.machine, None);
                Ok(DebugSession::done(request, &body, Vec::new()))
            }
            Command::AddBreakpoint => {
                let arguments: AddBreakpointArguments = DebugSession::arguments(request)?;
                self.change(request, |_, run| {
                    DebugSession::apply(
                        &mut run.machine,
                        DebugCommand::Break {
                            target: arguments.target.clone(),
                        },
                    )?;
                    let added = run.machine.state().debug.list_breakpoints.last().cloned();
                    Ok(
                        serde_json::to_value(DebugSession::breakpoint_list(&run.machine, added))
                            .unwrap_or(Json::Null),
                    )
                })
            }
            Command::RemoveBreakpoint => {
                let arguments: RemoveBreakpointArguments = DebugSession::arguments(request)?;
                let debug_command = match arguments {
                    RemoveBreakpointArguments::Id { id } => DebugCommand::Delete { id },
                    RemoveBreakpointArguments::Line { line, file } => {
                        DebugCommand::Clear { line, file }
                    }
                };
                self.change(request, |_, run| {
                    DebugSession::apply(&mut run.machine, debug_command.clone())?;
                    Ok(
                        serde_json::to_value(DebugSession::breakpoint_list(&run.machine, None))
                            .unwrap_or(Json::Null),
                    )
                })
            }
            Command::Answer => self.answer(request),
            Command::Context => self.context(request),
            Command::AgentContext => self.agent_context(request),
            Command::AgentAsk => self.agent_ask(request),
            Command::SetPrompt => {
                let arguments: SetPromptArguments = DebugSession::arguments(request)?;
                self.change(request, |_, run| {
                    DebugSession::apply(
                        &mut run.machine,
                        DebugCommand::Prompt {
                            prompt: arguments.prompt.clone(),
                        },
                    )?;
                    let prompt = run.machine.prompt_text().to_string();
                    Ok(serde_json::to_value(SetPromptBody { prompt }).unwrap_or(Json::Null))
                })
            }
            Command::Fork => self.fork(request),
            Command::Diff => self.diff(request),
            Command::Events => {
                let arguments: EventsArguments = DebugSession::arguments(request)?;
                let body = match arguments.after_seq {
                    Some(after_seq) => self.events_after(after_seq)?,
                    None => EventsBody {
                        list_events: Vec::new(),
                        last_seq: self
                            .store
                            .events(&self.run_id()?)?
                            .last()
                            .map_or(0, |event| event.seq),
                    },
                };
                Ok(DebugSession::done(request, &body, Vec::new()))
            }
        }
    }

    fn threads(&self, request: &Request) -> Result<Exchange, SessionError> {
        let run = self.store.open(&self.run_id()?)?;
        let state = run.machine.state();
        let list_threads = state
            .list_threads
            .iter()
            .map(|thread| Thread {
                id: thread.id + 1,
                name: match &thread.job {
                    None => DebugSession::SESSION_AGENT_THREAD.to_string(),
                    Some(job) => match state.map_jobs.get(job) {
                        Some(entry) => format!("job {job} ({})", entry.name),
                        None => format!("job {job}"),
                    },
                },
            })
            .collect();
        Ok(DebugSession::done(
            request,
            &ThreadsBody { list_threads },
            Vec::new(),
        ))
    }

    fn stack_trace(&self, request: &Request) -> Result<Exchange, SessionError> {
        let arguments: StackTraceArguments = DebugSession::arguments(request)?;
        let run = self.store.open(&self.run_id()?)?;
        let thread = DebugSession::thread_index(&run.machine, arguments.thread_id)?;
        let list_views = run.machine.thread_views();
        let list_frames: Vec<&FrameView> = list_views
            .get(thread)
            .map(|view| view.list_frames.iter().rev().collect())
            .unwrap_or_default();
        let total_frames = list_frames.len();
        let start = arguments.start_frame.unwrap_or(0);
        let levels = arguments
            .levels
            .filter(|levels| *levels > 0)
            .unwrap_or(total_frames);
        let program = run.machine.program();
        let listing = Listing::new(program);
        let list_stack_frames = list_frames
            .into_iter()
            .skip(start)
            .take(levels)
            .map(|frame| DebugSession::stack_frame(program, &listing, frame))
            .collect();
        Ok(DebugSession::done(
            request,
            &StackTraceBody {
                list_stack_frames,
                total_frames,
            },
            Vec::new(),
        ))
    }

    fn stack_frame(program: &RunaBin, listing: &Listing, frame: &FrameView) -> StackFrame {
        let span = program
            .source_map
            .function(frame.function)
            .and_then(|map| map.span_of(frame.pc));
        let line = span.map_or(frame.line, |span| span.start.line);
        let file = program
            .function(frame.function)
            .map_or(0, |function| function.file);
        StackFrame {
            id: frame.id,
            name: frame.name.clone(),
            source: Some(DebugSession::file_source(program, file)),
            line,
            file: frame.file.clone(),
            column: span.map_or(1, |span| span.start.column),
            end_line: span.map(|span| span.end.line),
            end_column: span.map(|span| span.end.column),
            instruction_pointer_reference: format!("{}:{}", frame.function.0, frame.pc.0),
            line_text: listing
                .line_in(frame.file.as_deref(), line)
                .unwrap_or_default()
                .to_string(),
        }
    }

    /// One of the program's files, by its index in the runa-bin's `sources`, as a source.
    fn file_source(program: &RunaBin, file: usize) -> Source {
        Source {
            name: Machine::source_name(program, file),
            path: None,
            source_reference: Some(DebugSession::SESSION_SOURCE_REFERENCE + file as u64),
        }
    }

    /// The index of the file a source names: by its reference, else its name or path; the entry's
    /// for none.
    fn file_index(
        program: &RunaBin,
        source_reference: Option<u64>,
        source: Option<&Source>,
    ) -> Result<usize, SessionError> {
        let reference = source_reference
            .or_else(|| source.and_then(|source| source.source_reference))
            .filter(|reference| *reference > 0);
        if let Some(reference) = reference {
            let index = usize::try_from(reference - DebugSession::SESSION_SOURCE_REFERENCE)
                .ok()
                .filter(|index| *index < program.list_sources.len());
            return index.ok_or(SessionError::NoSource { reference });
        }
        let named = source.and_then(|source| source.name.as_deref().or(source.path.as_deref()));
        Ok(Machine::source_index(program, named)?)
    }

    fn scopes(&self, request: &Request) -> Result<Exchange, SessionError> {
        let arguments: ScopesArguments = DebugSession::arguments(request)?;
        let run = self.store.open(&self.run_id()?)?;
        let frame = DebugSession::frame_view(&run.machine, arguments.frame_id)?;
        let frame_id = Some(arguments.frame_id);
        let mut list_scopes = Vec::new();
        for (name, kind, hint) in [
            ("Locals", ScopeKind::Locals, "locals"),
            ("Parameters", ScopeKind::Parameters, "arguments"),
            ("Run", ScopeKind::Run, ""),
        ] {
            let scope = ScopeRef {
                frame: frame_id,
                kind,
            };
            let map_values = DebugSession::scope_values(&run.machine, scope, Some(&frame));
            if kind == ScopeKind::Parameters && map_values.is_empty() {
                continue;
            }
            list_scopes.push(Scope {
                name: name.to_string(),
                presentation_hint: (!hint.is_empty()).then(|| hint.to_string()),
                variables_reference: Reference::Scope(scope).number(),
                named_variables: map_values.len(),
                expensive: false,
            });
        }
        list_scopes.push(Scope {
            name: DebugSession::SESSION_AGENT_SCOPE.to_string(),
            presentation_hint: None,
            variables_reference: Reference::Scope(ScopeRef {
                frame: frame_id,
                kind: ScopeKind::Agent,
            })
            .number(),
            named_variables: DebugSession::SESSION_AGENT_NAMES.len(),
            expensive: true,
        });
        list_scopes.push(Scope {
            name: "Globals".to_string(),
            presentation_hint: Some("globals".to_string()),
            variables_reference: Reference::Scope(ScopeRef::GLOBALS).number(),
            named_variables: run.machine.program().list_globals.len(),
            expensive: false,
        });
        Ok(DebugSession::done(
            request,
            &ScopesBody { list_scopes },
            Vec::new(),
        ))
    }

    fn variables(&self, request: &Request) -> Result<Exchange, SessionError> {
        let arguments: VariablesArguments = DebugSession::arguments(request)?;
        let reference = arguments.variables_reference;
        let no_reference = || SessionError::NoReference { reference };
        let run = self.store.open(&self.run_id()?)?;
        let machine = &run.machine;
        let decoded = Reference::of_number(reference).ok_or_else(no_reference)?;
        let scope = match decoded {
            Reference::Scope(scope) | Reference::Part { scope, .. } => scope,
        };
        let frame = match scope.frame {
            Some(frame_id) => {
                Some(DebugSession::frame_view(machine, frame_id).map_err(|_| no_reference())?)
            }
            None => None,
        };
        if scope.kind == ScopeKind::Agent {
            let job = scope
                .frame
                .and_then(|frame_id| DebugSession::thread_of_frame(machine, frame_id))
                .and_then(|thread| machine.state().list_threads.get(thread))
                .and_then(|thread| thread.job.clone());
            let body = DataFlow::new(machine.program(), &run.list_log).agent_context(
                &AgentQuery {
                    point: Point::End,
                    job,
                    limit: None,
                },
                self.store.agent_record(&machine.state().run_id).as_ref(),
            )?;
            let list_variables = DebugSession::agent_variables(&body, decoded, scope)?;
            return Ok(DebugSession::done(
                request,
                &VariablesBody { list_variables },
                Vec::new(),
            ));
        }
        let map_values = DebugSession::scope_values(machine, scope, frame.as_ref());
        let list_variables = match decoded {
            Reference::Scope(_) => map_values
                .iter()
                .enumerate()
                .map(|(index, (name, value))| {
                    let mut variable = DebugSession::variable(machine, name, value);
                    let is_composite = !DebugSession::parts(machine, name, value).is_empty();
                    if is_composite && Reference::can_name_part(index) {
                        variable.variables_reference = Reference::Part { scope, index }.number();
                    }
                    variable
                })
                .collect(),
            Reference::Part { index, .. } => {
                let (name, value) = map_values.iter().nth(index).ok_or_else(no_reference)?;
                DebugSession::parts(machine, name, value)
            }
        };
        Ok(DebugSession::done(
            request,
            &VariablesBody { list_variables },
            Vec::new(),
        ))
    }

    fn source(&self, request: &Request) -> Result<Exchange, SessionError> {
        let arguments: SourceArguments = DebugSession::arguments(request)?;
        let program = self.store.program(&self.run_id()?)?;
        let file = DebugSession::file_index(
            &program,
            arguments.source_reference,
            arguments.source.as_ref(),
        )?;
        Ok(DebugSession::done(
            request,
            &SourceBody {
                content: program
                    .list_sources
                    .get(file)
                    .map(|source| source.text.clone())
                    .unwrap_or_default(),
                mime_type: DebugSession::SESSION_SOURCE_MIME.to_string(),
            },
            Vec::new(),
        ))
    }

    fn set_breakpoints(&self, request: &Request) -> Result<Exchange, SessionError> {
        let arguments: SetBreakpointsArguments = DebugSession::arguments(request)?;
        let program = self.store.program(&self.run_id()?)?;
        let index = DebugSession::file_index(&program, None, arguments.source.as_ref())?;
        let file = Machine::source_name(&program, index);
        let list_targets = arguments
            .list_breakpoints
            .iter()
            .map(|breakpoint| BreakTarget::Line {
                line: breakpoint.line,
                file: file.clone(),
            })
            .collect();
        self.replace_breakpoints(
            request,
            &|target| matches!(target, BreakTarget::Line { file: of_file, .. } if *of_file == file),
            list_targets,
        )
    }

    fn set_exception_breakpoints(&self, request: &Request) -> Result<Exchange, SessionError> {
        let arguments: SetExceptionBreakpointsArguments = DebugSession::arguments(request)?;
        let mut list_targets = Vec::new();
        if arguments
            .list_filters
            .iter()
            .any(|filter| filter == Capabilities::FILTER_ASK)
        {
            list_targets.push(BreakTarget::Ask);
        }
        for option in &arguments.list_filter_options {
            match (option.filter_id.as_str(), option.condition.as_deref()) {
                (Capabilities::FILTER_ASK, _) => list_targets.push(BreakTarget::Ask),
                (Capabilities::FILTER_EVENT, Some(condition)) => {
                    list_targets.push(DebugSession::event_target(condition)?);
                }
                (_, _) => {}
            }
        }
        list_targets.dedup();
        self.replace_breakpoints(
            request,
            &|target| matches!(target, BreakTarget::Ask | BreakTarget::Event { .. }),
            list_targets,
        )
    }

    fn set_data_breakpoints(&self, request: &Request) -> Result<Exchange, SessionError> {
        let arguments: SetDataBreakpointsArguments = DebugSession::arguments(request)?;
        let list_targets = arguments
            .list_breakpoints
            .iter()
            .map(|breakpoint| BreakTarget::Watch {
                name: breakpoint.data_id.clone(),
            })
            .collect();
        self.replace_breakpoints(
            request,
            &|target| matches!(target, BreakTarget::Watch { .. }),
            list_targets,
        )
    }

    /// Make the breakpoints of one kind those asked for: remove the others of the kind, keep those
    /// already set, and set the rest, each as its own debugger input. A line breakpoint is of the
    /// kind, and kept, by its file named in full.
    fn replace_breakpoints(
        &self,
        request: &Request,
        is_of_kind: &dyn Fn(&BreakTarget) -> bool,
        list_targets: Vec<BreakTarget>,
    ) -> Result<Exchange, SessionError> {
        self.change(request, |_, run| {
            let machine = &run.machine;
            let in_full =
                |target: &BreakTarget| machine.line_target(target).unwrap_or(target.clone());
            let list_stale: Vec<usize> = machine
                .state()
                .debug
                .list_breakpoints
                .iter()
                .filter(|breakpoint| {
                    let target = in_full(&breakpoint.target);
                    is_of_kind(&target) && !list_targets.contains(&target)
                })
                .map(|breakpoint| breakpoint.id)
                .collect();
            for id in list_stale {
                DebugSession::apply(&mut run.machine, DebugCommand::Delete { id })?;
            }
            let mut list_breakpoints = Vec::new();
            for target in &list_targets {
                let (line, file) = match target {
                    BreakTarget::Line { line, file } => (Some(*line), file.clone()),
                    BreakTarget::Ask | BreakTarget::Event { .. } | BreakTarget::Watch { .. } => {
                        (None, None)
                    }
                };
                let machine = &run.machine;
                let kept = machine
                    .state()
                    .debug
                    .list_breakpoints
                    .iter()
                    .find(|breakpoint| {
                        machine
                            .line_target(&breakpoint.target)
                            .unwrap_or(breakpoint.target.clone())
                            == *target
                    })
                    .map(|breakpoint| breakpoint.id);
                let set = match kept {
                    Some(id) => Ok(id),
                    None => DebugSession::apply(
                        &mut run.machine,
                        DebugCommand::Break {
                            target: target.clone(),
                        },
                    )
                    .map(|_| run.machine.state().debug.breakpoint_count),
                };
                list_breakpoints.push(match set {
                    Ok(id) => Breakpoint {
                        id: Some(id),
                        verified: true,
                        line,
                        file,
                        message: None,
                    },
                    Err(error) => Breakpoint {
                        id: None,
                        verified: false,
                        line,
                        file,
                        message: Some(error.to_string()),
                    },
                });
            }
            Ok(serde_json::to_value(BreakpointsBody { list_breakpoints }).unwrap_or(Json::Null))
        })
    }

    fn resume(&self, request: &Request, command: Command) -> Result<Exchange, SessionError> {
        let _: ThreadArguments = DebugSession::arguments(request)?;
        let debug_command = match command {
            Command::Next => DebugCommand::Next,
            Command::StepIn => DebugCommand::Step,
            Command::StepOut => DebugCommand::Finish,
            _ => DebugCommand::Continue,
        };
        self.change(request, |_, run| {
            let reply = DebugSession::apply(&mut run.machine, debug_command.clone())?;
            let body = ResumeBody {
                all_threads_continued: true,
                instruction: DebugSession::instruction(reply),
            };
            Ok(serde_json::to_value(body).unwrap_or(Json::Null))
        })
    }

    /// Attach; with `stopOnEntry: false`, go on with a run stopped at entry, as `continue` does.
    fn attach(&self, request: &Request) -> Result<Exchange, SessionError> {
        let arguments: AttachArguments = DebugSession::arguments(request).unwrap_or_default();
        let run_id = self.run_id()?;
        let is_at_entry = self
            .store
            .open(&run_id)?
            .machine
            .state()
            .debug
            .paused
            .as_ref()
            .is_some_and(|paused| paused.reason == PauseReason::Entry);
        if arguments.stop_on_entry != Some(false) || !is_at_entry {
            return Ok(DebugSession::done(request, &Json::Null, Vec::new()));
        }
        self.change(request, |_, run| {
            let reply = DebugSession::apply(&mut run.machine, DebugCommand::Continue)?;
            let body = ResumeBody {
                all_threads_continued: true,
                instruction: DebugSession::instruction(reply),
            };
            Ok(serde_json::to_value(body).unwrap_or(Json::Null))
        })
    }

    fn instruction(reply: Reply) -> Option<Instruction> {
        let text = reply.text?;
        Some(Instruction {
            text,
            thread_id: reply.thread + 1,
            job: reply.job,
        })
    }

    fn set_variable(&self, request: &Request) -> Result<Exchange, SessionError> {
        let arguments: SetVariableArguments = DebugSession::arguments(request)?;
        let not_settable = || SessionError::NotSettable {
            name: arguments.name.clone(),
        };
        let frame_id = match Reference::of_number(arguments.variables_reference) {
            Some(Reference::Scope(ScopeRef {
                frame: Some(frame_id),
                kind: ScopeKind::Locals | ScopeKind::Parameters,
            })) => Some(frame_id),
            None if arguments.variables_reference == 0 => None,
            _ => return Err(not_settable()),
        };
        self.change(request, |_, run| {
            let state = run.machine.state();
            let thread = match frame_id {
                Some(frame_id) => DebugSession::thread_of_frame(&run.machine, frame_id)
                    .ok_or(SessionError::NoFrame { frame_id })?,
                None => DebugSession::thread_of_job(&run.machine, arguments.job.as_deref())?,
            };
            let entry = state.list_threads.get(thread).ok_or_else(not_settable)?;
            let is_innermost = frame_id.is_none_or(|frame_id| {
                entry
                    .list_stack
                    .last()
                    .is_some_and(|frame| frame.id == frame_id)
            });
            if !is_innermost {
                return Err(not_settable());
            }
            let job = entry.job.clone();
            DebugSession::apply(
                &mut run.machine,
                DebugCommand::Assign {
                    name: arguments.name.clone(),
                    value: DebugSession::json_or_text(&arguments.value),
                    job: job.clone(),
                },
            )?;
            let value = run.machine.print(&arguments.name, job.as_deref())?;
            let shown = DebugSession::variable(&run.machine, &arguments.name, &value);
            Ok(serde_json::to_value(SetVariableBody {
                value: shown.value,
                kind: shown.kind,
                variables_reference: 0,
            })
            .unwrap_or(Json::Null))
        })
    }

    fn evaluate(&self, request: &Request) -> Result<Exchange, SessionError> {
        let arguments: EvaluateArguments = DebugSession::arguments(request)?;
        let run = self.store.open(&self.run_id()?)?;
        let machine = &run.machine;
        let frame = match (arguments.frame_id, &arguments.job) {
            (Some(frame_id), _) => Some(DebugSession::frame_view(machine, frame_id)?),
            (None, job) => {
                let thread = DebugSession::thread_of_job(machine, job.as_deref())?;
                machine
                    .thread_views()
                    .get(thread)
                    .and_then(|view| view.list_frames.last().cloned())
            }
        };
        let expression = arguments.expression.trim();
        let value = DebugSession::read_name(machine, frame.as_ref(), expression)?;
        let shown = DebugSession::variable(machine, expression, &value);
        let body = EvaluateBody {
            result: shown.value,
            kind: shown.kind,
            variables_reference: 0,
            value: serde_json::to_value(&value).unwrap_or(Json::Null),
        };
        Ok(DebugSession::done(request, &body, Vec::new()))
    }

    /// A name's value where a frame is: a variable of the frame, a global or a run name, or a part
    /// of one: `check.out`, `issues[0]`.
    fn read_name(
        machine: &Machine,
        frame: Option<&FrameView>,
        expression: &str,
    ) -> Result<Value, SessionError> {
        let no_variable = || {
            SessionError::Run(RunError::NoVariable {
                name: expression.to_string(),
            })
        };
        let whole = DebugSession::lookup(machine, frame, expression);
        if let Some(value) = whole {
            return Ok(value);
        }
        let (head, part) = match expression.split_once('[') {
            Some((head, rest)) => (head, format!("[{rest}")),
            None => match expression.split_once('.') {
                Some((head, field)) => (head, field.to_string()),
                None => return Err(no_variable()),
            },
        };
        let value = DebugSession::lookup(machine, frame, head).ok_or_else(no_variable)?;
        DebugSession::part_value(machine, &value, &part).ok_or_else(no_variable)
    }

    fn lookup(machine: &Machine, frame: Option<&FrameView>, name: &str) -> Option<Value> {
        let frame_id = frame.map(|frame| frame.id);
        let module = frame
            .and_then(|frame| machine.program().function(frame.function))
            .map(|function| function.module.as_str())
            .filter(|module| !module.is_empty());
        if let Some(module) = module {
            let in_module = DebugSession::scope_values(machine, ScopeRef::GLOBALS, frame)
                .get(&format!("{module}.{name}"))
                .cloned();
            let is_local = frame.is_some_and(|frame| frame.map_variables.contains_key(name));
            if in_module.is_some() && !is_local {
                return in_module;
            }
        }
        [
            ScopeRef {
                frame: frame_id,
                kind: ScopeKind::Locals,
            },
            ScopeRef {
                frame: frame_id,
                kind: ScopeKind::Parameters,
            },
            ScopeRef::GLOBALS,
            ScopeRef {
                frame: frame_id,
                kind: ScopeKind::Run,
            },
        ]
        .into_iter()
        .find_map(|scope| {
            DebugSession::scope_values(machine, scope, frame)
                .get(name)
                .cloned()
        })
    }

    fn inspect(&self, request: &Request) -> Result<Exchange, SessionError> {
        let run = self.store.open(&self.run_id()?)?;
        let inspection = run.machine.inspect(&run.list_log);
        let mut list_places: Vec<(Option<&str>, usize)> = inspection
            .list_threads
            .iter()
            .flat_map(|thread| {
                thread
                    .list_frames
                    .iter()
                    .map(|frame| (frame.file.as_deref(), frame.line))
            })
            .collect();
        list_places.extend(
            inspection
                .paused
                .iter()
                .map(|paused| (paused.file.as_deref(), paused.line)),
        );
        list_places.extend(
            inspection
                .list_trace
                .iter()
                .filter_map(|event| event.line().map(|line| (event.file(), line))),
        );
        let list_breakpoints = DebugSession::breakpoint_places(&run.machine);
        list_places.extend(
            list_breakpoints
                .iter()
                .map(|(file, line)| (file.as_deref(), *line)),
        );
        let listing = Listing::new(run.machine.program());
        let map_lines = listing.entry_lines(list_places.iter().copied());
        let map_files = listing.file_lines(list_places.iter().copied());
        Ok(DebugSession::done(
            request,
            &InspectBody {
                run: inspection,
                map_lines,
                map_files,
            },
            Vec::new(),
        ))
    }

    fn breakpoint_list(
        machine: &Machine,
        added: Option<runa_rt_core::Breakpoint>,
    ) -> BreakpointListBody {
        let list_places = DebugSession::breakpoint_places(machine);
        let listing = Listing::new(machine.program());
        let places = || {
            list_places
                .iter()
                .map(|(file, line)| (file.as_deref(), *line))
        };
        BreakpointListBody {
            list_breakpoints: machine.state().debug.list_breakpoints.clone(),
            added,
            map_lines: listing.entry_lines(places()),
            map_files: listing.file_lines(places()),
            entry: Machine::source_name(machine.program(), 0),
        }
    }

    /// The file and line of each line breakpoint, its file named in full.
    fn breakpoint_places(machine: &Machine) -> Vec<(Option<String>, usize)> {
        machine
            .state()
            .debug
            .list_breakpoints
            .iter()
            .filter_map(
                |breakpoint| match machine.line_target(&breakpoint.target).ok()? {
                    BreakTarget::Line { line, file } => Some((file, line)),
                    BreakTarget::Ask | BreakTarget::Event { .. } | BreakTarget::Watch { .. } => {
                        None
                    }
                },
            )
            .collect()
    }

    fn answer(&self, request: &Request) -> Result<Exchange, SessionError> {
        let arguments: AnswerArguments = DebugSession::arguments(request)?;
        self.change(request, |_, run| {
            DebugSession::apply(
                &mut run.machine,
                DebugCommand::Answer {
                    value: arguments.value.clone(),
                    why: arguments.why.clone().unwrap_or_default(),
                    job: arguments.job.clone(),
                },
            )?;
            let pending = run
                .machine
                .state()
                .list_threads
                .iter()
                .find(|thread| thread.job == arguments.job)
                .and_then(|thread| thread.pending.clone());
            let stopped = run.machine.state().status == RunStatus::Paused;
            Ok(serde_json::to_value(AnswerBody { pending, stopped }).unwrap_or(Json::Null))
        })
    }

    fn context(&self, request: &Request) -> Result<Exchange, SessionError> {
        let arguments: ContextArguments = DebugSession::arguments(request)?;
        let run_id = self.run_id()?;
        let program = self.store.program(&run_id)?;
        let list_events = self.store.events(&run_id)?;
        let point = match (arguments.seq, arguments.at.as_deref()) {
            (Some(seq), _) => Point::Seq { seq },
            (None, Some(at)) => DebugSession::point_at(&program, at)?,
            (None, None) => Point::End,
        };
        let context = DataFlow::new(&program, &list_events).context_at(point)?;
        Ok(DebugSession::done(request, &context, Vec::new()))
    }

    fn agent_context(&self, request: &Request) -> Result<Exchange, SessionError> {
        let arguments: AgentContextArguments = DebugSession::arguments(request)?;
        let run_id = self.run_id()?;
        let program = self.store.program(&run_id)?;
        let list_events = self.store.events(&run_id)?;
        let point = match (arguments.seq, arguments.at.as_deref()) {
            (Some(seq), _) => Point::Seq { seq },
            (None, Some(at)) => DebugSession::point_at(&program, at)?,
            (None, None) => Point::End,
        };
        let body = DataFlow::new(&program, &list_events).agent_context(
            &AgentQuery {
                point,
                job: arguments.job,
                limit: arguments.limit,
            },
            self.store.agent_record(&run_id).as_ref(),
        )?;
        Ok(DebugSession::done(request, &body, Vec::new()))
    }

    fn agent_ask(&self, request: &Request) -> Result<Exchange, SessionError> {
        let arguments: AgentAskArguments = DebugSession::arguments(request)?;
        let run_id = self.run_id()?;
        let state = self.store.open(&run_id)?.machine.state().clone();
        let ask = AgentAsk {
            question: arguments.question,
            fork: arguments.fork.filter(|fork| !fork.is_empty()),
            job: arguments.job,
        };
        let body = ask.ask(&state, self.store.agent_record(&run_id).as_ref())?;
        Ok(DebugSession::done(request, &body, Vec::new()))
    }

    /// The `Agent` scope's variables, or the parts of one: `model`; `context`, each entry `[i]
    /// role` with its text, newest last; `memory`, each file by its path with its text.
    fn agent_variables(
        body: &AgentContext,
        decoded: Reference,
        scope: ScopeRef,
    ) -> Result<Vec<Variable>, SessionError> {
        let quoted = |text: &str| serde_json::to_string(text).unwrap_or_default();
        let leaf = |name: String, value: String, kind: &str| Variable {
            evaluate_name: name.clone(),
            name,
            value,
            kind: kind.to_string(),
            variables_reference: 0,
        };
        match decoded {
            Reference::Scope(_) => {
                let counted = |count: usize, one: &str, many: &str| {
                    format!("{count} {}", if count == 1 { one } else { many })
                };
                let entries = counted(body.omitted + body.list_entries.len(), "entry", "entries");
                let context_value = match (&body.problem, body.context_tokens) {
                    (Some(problem), _) if body.list_entries.is_empty() => problem.clone(),
                    (_, Some(tokens)) => format!("{entries} · {tokens} tokens"),
                    (_, None) => entries,
                };
                let list_values = [
                    (quoted(body.model.as_deref().unwrap_or_default()), "text"),
                    (context_value, "context"),
                    (counted(body.list_memory.len(), "file", "files"), "memory"),
                ];
                Ok(DebugSession::SESSION_AGENT_NAMES
                    .iter()
                    .zip(list_values)
                    .enumerate()
                    .map(|(index, (name, (value, kind)))| Variable {
                        variables_reference: if index == 0 {
                            0
                        } else {
                            Reference::Part { scope, index }.number()
                        },
                        ..leaf((*name).to_string(), value, kind)
                    })
                    .collect())
            }
            Reference::Part { index: 1, .. } => Ok(body
                .list_entries
                .iter()
                .map(|entry| {
                    let role = serde_json::to_value(entry.role)
                        .ok()
                        .and_then(|role| role.as_str().map(str::to_string))
                        .unwrap_or_default();
                    leaf(
                        format!("[{}] {role}", entry.index),
                        quoted(&entry.text),
                        "text",
                    )
                })
                .collect()),
            Reference::Part { index: 2, .. } => Ok(body
                .list_memory
                .iter()
                .map(|file| leaf(file.path.clone(), quoted(&file.text), "text"))
                .collect()),
            Reference::Part { .. } => Err(SessionError::NoReference {
                reference: decoded.number(),
            }),
        }
    }

    fn fork(&self, request: &Request) -> Result<Exchange, SessionError> {
        let arguments: ForkArguments = DebugSession::arguments(request)?;
        let parent = self.run_id()?;
        let program = self.store.program(&parent)?;
        let list_events = self.store.events(&parent)?;
        let run_id = arguments
            .run_id
            .clone()
            .unwrap_or_else(|| self.store.fresh_run_id(&format!("{parent}-fork")));
        let mut shell = SystemShell::new();
        let mut env = Env {
            shell: &mut shell,
            now_ms: DebugSession::now_ms(),
        };
        let forked = DataFlow::new(&program, &list_events).fork(
            &ForkRequest {
                run_id: run_id.clone(),
                session_id: arguments.session.clone(),
                at_seq: arguments.seq,
                change: arguments.change.clone(),
            },
            &mut env,
        )?;
        drop(self.store.create(forked.machine)?);
        let body = ForkBody {
            run: run_id,
            parent,
            session: arguments.session,
            instruction: forked.reply.text,
        };
        Ok(DebugSession::done(request, &body, Vec::new()))
    }

    fn diff(&self, request: &Request) -> Result<Exchange, SessionError> {
        let arguments: DiffArguments = DebugSession::arguments(request)?;
        let base = match arguments.base {
            Some(base) => base,
            None => self.run_id()?,
        };
        let program_a = self.store.program(&base)?;
        let program_b = self.store.program(&arguments.other)?;
        let list_a = self.store.events(&base)?;
        let list_b = self.store.events(&arguments.other)?;
        let diff = RunDiff::between(
            &DataFlow::new(&program_a, &list_a),
            &DataFlow::new(&program_b, &list_b),
        )?;
        Ok(DebugSession::done(request, &diff, Vec::new()))
    }

    /// Carry out a request that changes the run: open it under its lock, let `act` apply its
    /// inputs, keep what they wrote, and give back the body with the events written.
    fn change(
        &self,
        request: &Request,
        act: impl FnOnce(&DebugSession, &mut OpenRun) -> Result<Json, SessionError>,
    ) -> Result<Exchange, SessionError> {
        let mut run = self.store.open(&self.run_id()?)?;
        let seq_before = run.machine.state().seq;
        let acted = act(self, &mut run);
        run.commit()?;
        let body = acted?;
        let list_new: Vec<_> = run
            .list_log
            .iter()
            .filter(|event| event.seq > seq_before)
            .cloned()
            .collect();
        let list_events =
            EventMapper::new(run.machine.program(), &run.machine.state().map_jobs).map(&list_new);
        Ok(DebugSession::done(request, &body, list_events))
    }

    fn apply(machine: &mut Machine, command: DebugCommand) -> Result<Reply, RunError> {
        let mut shell = SystemShell::new();
        let mut env = Env {
            shell: &mut shell,
            now_ms: DebugSession::now_ms(),
        };
        machine.apply(Input::Debug { command }, &mut env)
    }

    fn thread_index(machine: &Machine, thread_id: usize) -> Result<usize, SessionError> {
        thread_id
            .checked_sub(1)
            .filter(|thread| *thread < machine.state().list_threads.len())
            .ok_or(SessionError::NoThread { thread_id })
    }

    /// The thread a subagent runs a job in, or the session's own agent's for none.
    fn thread_of_job(machine: &Machine, job: Option<&str>) -> Result<usize, SessionError> {
        machine
            .state()
            .list_threads
            .iter()
            .position(|thread| thread.job.as_deref() == job)
            .ok_or_else(|| {
                SessionError::Run(RunError::NoSuchJob {
                    job: job.unwrap_or_default().to_string(),
                })
            })
    }

    fn thread_of_frame(machine: &Machine, frame_id: u64) -> Option<usize> {
        machine
            .state()
            .list_threads
            .iter()
            .position(|thread| thread.list_stack.iter().any(|frame| frame.id == frame_id))
    }

    fn frame_view(machine: &Machine, frame_id: u64) -> Result<FrameView, SessionError> {
        machine
            .thread_views()
            .into_iter()
            .flat_map(|thread| thread.list_frames)
            .find(|frame| frame.id == frame_id)
            .ok_or(SessionError::NoFrame { frame_id })
    }

    /// The names a scope holds, with their values, in the order their references count them.
    fn scope_values(
        machine: &Machine,
        scope: ScopeRef,
        frame: Option<&FrameView>,
    ) -> BTreeMap<String, Value> {
        let program = machine.program();
        match scope.kind {
            ScopeKind::Locals | ScopeKind::Parameters => {
                let Some(frame) = frame else {
                    return BTreeMap::new();
                };
                let is_wanted = scope.kind == ScopeKind::Parameters;
                frame
                    .map_variables
                    .iter()
                    .filter(|(name, _)| {
                        DebugSession::is_parameter(program, frame, name) == is_wanted
                    })
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect()
            }
            ScopeKind::Run => {
                let state = machine.state();
                let frame_text = |text: Option<&str>| Value::text(text.unwrap_or_default());
                BTreeMap::from([
                    (
                        "agent.harness".to_string(),
                        Value::text(state.harness.as_deref().unwrap_or_default()),
                    ),
                    (
                        "agent.model".to_string(),
                        Value::text(state.model.as_deref().unwrap_or_default()),
                    ),
                    (
                        "error".to_string(),
                        frame_text(frame.map(|frame| frame.error.as_str())),
                    ),
                    (
                        "subject".to_string(),
                        frame_text(frame.map(|frame| frame.subject.as_str())),
                    ),
                    (
                        Machine::MACHINE_PROMPT_NAME.to_string(),
                        Value::text(machine.prompt_text()),
                    ),
                ])
            }
            ScopeKind::Agent => BTreeMap::new(),
            ScopeKind::Globals => program
                .list_globals
                .iter()
                .map(|global| {
                    let value = match &global.value {
                        GlobalValue::Text { text } => Value::text(text),
                        GlobalValue::List { list_items } => Value::List {
                            list_items: list_items.clone(),
                        },
                    };
                    (Machine::global_name(program, global), value)
                })
                .collect(),
        }
    }

    fn is_parameter(program: &RunaBin, frame: &FrameView, name: &str) -> bool {
        let param_count = program
            .function(frame.function)
            .map_or(0, |function| function.param_count);
        program
            .source_map
            .function(frame.function)
            .and_then(|map| {
                map.locals_at(frame.pc)
                    .get(name)
                    .map(|local| local.slot.0 < param_count)
            })
            .unwrap_or(false)
    }

    /// A variable as shown, with no reference to its parts.
    fn variable(machine: &Machine, name: &str, value: &Value) -> Variable {
        Variable {
            name: name.to_string(),
            value: DebugSession::shown(machine, value),
            kind: value.kind_name().to_string(),
            variables_reference: 0,
            evaluate_name: name.to_string(),
        }
    }

    /// A value as shown: text quoted, a list as JSON, an answer as yes or no, a command by how it
    /// exited, a job by its status and result.
    fn shown(machine: &Machine, value: &Value) -> String {
        match value {
            Value::Job { job } => {
                let status = machine
                    .state()
                    .map_jobs
                    .get(job)
                    .and_then(|entry| serde_json::to_value(entry.status).ok())
                    .and_then(|status| status.as_str().map(str::to_string))
                    .unwrap_or_default();
                format!("job {job} ({status}): {}", machine.shown(value))
            }
            Value::Text { .. }
            | Value::List { .. }
            | Value::Answer { .. }
            | Value::Command { .. }
            | Value::Cursor { .. }
            | Value::Counter { .. } => Variable::shown_value(value),
        }
    }

    /// The parts of a value, each a variable with none of its own.
    fn parts(machine: &Machine, name: &str, value: &Value) -> Vec<Variable> {
        let part = |field: &str, evaluate_name: String, part_value: &Value| Variable {
            evaluate_name,
            ..DebugSession::variable(machine, field, part_value)
        };
        match value {
            Value::List { list_items } => list_items
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let field = format!("[{index}]");
                    part(&field, format!("{name}{field}"), &Value::text(item))
                })
                .collect(),
            Value::Command { .. } | Value::Job { .. } => DebugSession::fields_of(value)
                .iter()
                .filter_map(|field| {
                    DebugSession::part_value(machine, value, field)
                        .map(|part_value| part(field, format!("{name}.{field}"), &part_value))
                })
                .collect(),
            Value::Text { .. }
            | Value::Answer { .. }
            | Value::Cursor { .. }
            | Value::Counter { .. } => Vec::new(),
        }
    }

    fn fields_of(value: &Value) -> &'static [&'static str] {
        match value {
            Value::Command { .. } => &["ok", "out", "code"],
            Value::Job { .. } => &["status", "result", "error"],
            Value::Text { .. }
            | Value::List { .. }
            | Value::Answer { .. }
            | Value::Cursor { .. }
            | Value::Counter { .. } => &[],
        }
    }

    /// A part of a value: `out` of a command, `result` of a job, `[2]` of a list.
    fn part_value(machine: &Machine, value: &Value, part: &str) -> Option<Value> {
        match value {
            Value::List { list_items } => {
                let index = part
                    .strip_prefix('[')?
                    .strip_suffix(']')?
                    .parse::<usize>()
                    .ok()?;
                list_items.get(index).map(|item| Value::text(item))
            }
            Value::Command { ok, out, code } => match part {
                "ok" => Some(Value::Answer { yes: *ok }),
                "out" => Some(Value::text(out)),
                "code" => Some(Value::text(&code.to_string())),
                _ => None,
            },
            Value::Job { job } => {
                let entry = machine.state().map_jobs.get(job)?;
                match part {
                    "status" => serde_json::to_value(entry.status)
                        .ok()
                        .and_then(|status| status.as_str().map(Value::text)),
                    "result" => Some(entry.result.clone().unwrap_or_else(|| Value::text(""))),
                    "error" => Some(Value::text(&entry.error)),
                    _ => None,
                }
            }
            Value::Text { .. }
            | Value::Answer { .. }
            | Value::Cursor { .. }
            | Value::Counter { .. } => None,
        }
    }

    fn arguments<T: DeserializeOwned>(request: &Request) -> Result<T, SessionError> {
        let arguments = match &request.arguments {
            Json::Null => json!({}),
            arguments => arguments.clone(),
        };
        serde_json::from_value(arguments).map_err(|source| SessionError::Arguments {
            command: request.command.clone(),
            source,
        })
    }

    fn done<T: Serialize>(request: &Request, body: &T, list_events: Vec<EventMessage>) -> Exchange {
        Exchange {
            response: Response {
                seq: 0,
                request_seq: request.seq,
                success: true,
                command: request.command.clone(),
                message: None,
                body: serde_json::to_value(body).unwrap_or(Json::Null),
            },
            list_events,
        }
    }

    fn json_or_text(text: &str) -> Json {
        serde_json::from_str(text).unwrap_or_else(|_| json!(text))
    }

    fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0)
    }
}
