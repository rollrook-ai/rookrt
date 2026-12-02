use crate::error::RunError;
use crate::event::{EventBody, ToldKind, WrittenBy};
use crate::glob::Glob;
use crate::machine::{Machine, Reply};
use crate::shell::Shell;
use crate::state::{AnswerValue, Mode, Pending, Place, PromptSource, RunStatus};
use runa_bin::{Event as HandlerEvent, FunctionId, Handler, InstructionId, Op};
use serde::{Deserialize, Serialize};

/// The debugger's hold on a run: its breakpoints, how it steps, and where it stopped.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DebugState {
    /// The breakpoints, in the order set.
    #[serde(rename = "breakpoints")]
    pub list_breakpoints: Vec<Breakpoint>,
    /// How many breakpoints have been set, for the next one's id.
    pub breakpoint_count: usize,
    /// How the run is being stepped, until it next stops.
    pub step: Option<StepMode>,
    /// Where the run went on from, which it does not stop at again before running something else.
    pub skip: Option<StopPoint>,
    /// Where the run is stopped, while it is.
    pub paused: Option<PausedAt>,
    /// A stop asked for by a watch, taken before the next instruction.
    pub pause_request: Option<PauseReason>,
}

/// A breakpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Breakpoint {
    /// Its id, from 1.
    pub id: usize,
    /// What it stops on.
    pub target: BreakTarget,
    /// For a line breakpoint, the statement entries it stops at.
    #[serde(rename = "places")]
    pub list_places: Vec<Place>,
    /// How many times it has stopped the run.
    pub hits: usize,
}

/// What a breakpoint stops on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BreakTarget {
    /// Before the statements on a line of a file.
    Line {
        /// The line.
        line: usize,
        /// The file, as the runa-bin's `sources` name it, or the end of its path
        /// (`diagnose.runa`); the entry's when left out. A breakpoint set keeps the file's full
        /// name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
    },
    /// Before every `ask`.
    Ask,
    /// Before the first instruction of a handler an event sets off.
    Event {
        /// The event.
        event: HandlerEvent,
        /// A glob the subject must match, or the handler's own pattern; `None` for any.
        pattern: Option<String>,
    },
    /// After an instruction writes a variable of a name.
    Watch {
        /// The name.
        name: String,
    },
}

/// How the run is being stepped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StepMode {
    /// Stop at the next statement, in any frame: into calls.
    Step,
    /// Stop at the next statement of a frame no deeper than this one: over calls.
    Next {
        /// The thread stepped.
        thread: usize,
        /// The depth of its stack when stepping began.
        depth: usize,
    },
    /// Stop once the frame stepping began in has been popped.
    Finish {
        /// The thread stepped.
        thread: usize,
        /// The depth of its stack when stepping began.
        depth: usize,
    },
    /// Stop at the next statement, wherever it is.
    Pause,
}

/// A place in a run: a thread, a frame and an instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopPoint {
    /// The thread.
    pub thread: usize,
    /// The frame.
    pub frame: u64,
    /// The instruction.
    pub pc: InstructionId,
}

/// Where a run stopped, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PausedAt {
    /// The thread that stopped.
    pub thread: usize,
    /// Its innermost frame, when it had one.
    pub frame: Option<u64>,
    /// That frame's function.
    pub function: Option<FunctionId>,
    /// The instruction it stopped before.
    pub pc: Option<InstructionId>,
    /// The line of that instruction.
    pub line: usize,
    /// The file of the line, as the runa-bin's `sources` name it; `None` for source from a string,
    /// and in states saved before programs had many files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Why it stopped.
    pub reason: PauseReason,
}

/// Why a run stopped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PauseReason {
    /// A line, `ask` or event breakpoint.
    Breakpoint {
        /// Its id.
        id: usize,
    },
    /// A watch.
    Watch {
        /// Its id.
        id: usize,
        /// The variable written.
        name: String,
    },
    /// `step`.
    Step,
    /// `next`.
    Next,
    /// `finish`.
    Finish,
    /// `pause`.
    Pause,
    /// A fork, stopped at the point it was made, to be changed and moved on.
    Fork,
    /// A run in debug mode, stopped as it starts, before its first statement.
    Entry,
}

/// A debugger command that changes the run, written to its log as an input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum DebugCommand {
    /// Set a breakpoint.
    Break {
        /// What it stops on.
        target: BreakTarget,
    },
    /// Remove a breakpoint by its id.
    Delete {
        /// The id.
        id: usize,
    },
    /// Remove the breakpoints on a line of a file.
    Clear {
        /// The line.
        line: usize,
        /// The file, as a line breakpoint names it; the entry's when left out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
    },
    /// Go on to the next statement, into calls.
    Step,
    /// Go on to the next statement of this frame, over calls.
    Next,
    /// Go on until this frame ends.
    Finish,
    /// Go on to the next breakpoint.
    Continue,
    /// Stop at the next statement.
    Pause,
    /// Give a variable of the innermost frame a value.
    Assign {
        /// The variable.
        name: String,
        /// Its value, as a Python literal: `"text"`, `3`, `[1, 2]`, `{"k": None}`.
        value: String,
        /// The job whose thread it is in; `None` for the session's own agent.
        job: Option<String>,
    },
    /// Answer the question the run waits on, in the agent's place.
    Answer {
        /// The answer, as JSON: `true`, `["a", "b"]`, `"text"`, a window's number or `null`.
        value: serde_json::Value,
        /// Why.
        why: String,
        /// The job the question is from; `None` for the session's own agent.
        job: Option<String>,
    },
    /// Give the run its prompt, or another, before it begins.
    Prompt {
        /// The prompt.
        prompt: String,
    },
}

impl Machine {
    /// The reason a debugger answer carries when none is given.
    pub const MACHINE_DEBUGGER_WHY: &'static str = "answered from the debugger";
    /// How the debugger and a fork give an answer, as JSON.
    pub const MACHINE_ANSWER_JSON_HINT: &'static str = "give it as JSON: true or false, [\"a\", \"b\"], \"text\" (a choice too), a window's number in the list, {\"app\": \"…\", \"title\": \"…\"}, an array of those, or null for no window";

    pub(crate) fn check_debug(&self, command: &DebugCommand) -> Result<(), RunError> {
        let is_fork_stop = self
            .state
            .debug
            .paused
            .as_ref()
            .is_some_and(|paused| paused.reason == PauseReason::Fork);
        let is_allowed = self.state.mode == Mode::Debug
            || (is_fork_stop && matches!(command, DebugCommand::Assign { .. }));
        if !is_allowed {
            return Err(RunError::NotDebugMode);
        }
        match command {
            DebugCommand::Break {
                target: BreakTarget::Line { line, file },
            } => {
                let index = Machine::source_index(&self.program, file.as_deref())?;
                if self.places_on_line(index, *line).is_empty() {
                    Err(RunError::NoStatementOnLine {
                        line: *line,
                        file: (index > 0)
                            .then(|| Machine::source_name(&self.program, index))
                            .flatten(),
                    })
                } else {
                    Ok(())
                }
            }
            DebugCommand::Delete { id }
                if !self
                    .state
                    .debug
                    .list_breakpoints
                    .iter()
                    .any(|breakpoint| breakpoint.id == *id) =>
            {
                Err(RunError::NoBreakpoint {
                    what: id.to_string(),
                })
            }
            DebugCommand::Clear { line, file } => {
                let target = self.line_target(&BreakTarget::Line {
                    line: *line,
                    file: file.clone(),
                })?;
                if self.breakpoints_at(&target).is_empty() {
                    Err(RunError::NoBreakpoint {
                        what: format!(
                            "on {}",
                            Machine::place_text(&self.program, file.as_deref(), *line)
                        ),
                    })
                } else {
                    Ok(())
                }
            }
            DebugCommand::Assign { name, value, job } => {
                Machine::parse_literal(value)?;
                self.variable_slot(name, job.as_deref()).map(|_| ())
            }
            DebugCommand::Answer { value, job, .. } => {
                self.debugger_answer(value, job.as_deref()).map(|_| ())
            }
            DebugCommand::Prompt { .. } if self.state.is_begun => Err(RunError::PromptFixed),
            _ => Ok(()),
        }
    }

    pub(crate) fn debug(&mut self, command: DebugCommand, shell: &mut dyn Shell) -> Reply {
        match command {
            DebugCommand::Break { target } => {
                self.state.debug.breakpoint_count += 1;
                let target = self.line_target(&target).unwrap_or(target);
                let list_places = match &target {
                    BreakTarget::Line { line, file } => {
                        Machine::source_index(&self.program, file.as_deref())
                            .map(|index| self.places_on_line(index, *line))
                            .unwrap_or_default()
                    }
                    BreakTarget::Ask | BreakTarget::Event { .. } | BreakTarget::Watch { .. } => {
                        Vec::new()
                    }
                };
                let breakpoint = Breakpoint {
                    id: self.state.debug.breakpoint_count,
                    target,
                    list_places,
                    hits: 0,
                };
                self.state.debug.list_breakpoints.push(breakpoint.clone());
                self.emit(0, EventBody::BreakpointSet { breakpoint });
            }
            DebugCommand::Delete { id } => {
                self.state
                    .debug
                    .list_breakpoints
                    .retain(|breakpoint| breakpoint.id != id);
                self.emit(0, EventBody::BreakpointCleared { id });
            }
            DebugCommand::Clear { line, file } => {
                let list_cleared = self
                    .line_target(&BreakTarget::Line { line, file })
                    .map(|target| self.breakpoints_at(&target))
                    .unwrap_or_default();
                self.state
                    .debug
                    .list_breakpoints
                    .retain(|breakpoint| !list_cleared.contains(&breakpoint.id));
                for id in list_cleared {
                    self.emit(0, EventBody::BreakpointCleared { id });
                }
            }
            DebugCommand::Continue => {
                self.state.debug.step = None;
                return self.resume_paused(shell, "continue");
            }
            DebugCommand::Step => {
                self.state.debug.step = Some(StepMode::Step);
                return self.resume_paused(shell, "step");
            }
            DebugCommand::Next | DebugCommand::Finish => {
                let thread = self
                    .state
                    .debug
                    .paused
                    .as_ref()
                    .map_or(0, |paused| paused.thread);
                let depth = self
                    .thread(thread)
                    .map_or(0, |entry| entry.list_stack.len());
                let is_next = command == DebugCommand::Next;
                self.state.debug.step = Some(if is_next {
                    StepMode::Next { thread, depth }
                } else {
                    StepMode::Finish { thread, depth }
                });
                return self.resume_paused(shell, if is_next { "next" } else { "finish" });
            }
            DebugCommand::Pause => self.state.debug.step = Some(StepMode::Pause),
            DebugCommand::Assign { name, value, job } => {
                if let (Ok((thread, slot)), Ok(constant)) = (
                    self.variable_slot(&name, job.as_deref()),
                    Machine::parse_literal(&value),
                ) {
                    self.write_slot(thread, slot, &constant, WrittenBy::Debugger);
                }
            }
            DebugCommand::Answer { value, why, job } => {
                if let Ok(answer) = self.debugger_answer(&value, job.as_deref()) {
                    let why = if why.is_empty() {
                        Machine::MACHINE_DEBUGGER_WHY.to_string()
                    } else {
                        why
                    };
                    let given = Machine::answered_by_debugger(answer, &why);
                    self.take_answer(job.as_deref(), given);
                }
            }
            DebugCommand::Prompt { prompt } => {
                self.set_prompt(prompt, PromptSource::Debugger);
                self.state.is_prompt_told = false;
            }
        }
        Reply::default()
    }

    /// Go on from where the run stopped, handing back what its agent is to do next.
    pub(crate) fn resume_paused(&mut self, shell: &mut dyn Shell, by: &str) -> Reply {
        let Some(paused) = self.state.debug.paused.take() else {
            return Reply::default();
        };
        if let (Some(frame), Some(pc)) = (paused.frame, paused.pc) {
            self.state.debug.skip = Some(StopPoint {
                thread: paused.thread,
                frame,
                pc,
            });
        }
        self.state.status = RunStatus::Running;
        self.emit(paused.thread, EventBody::Resumed { by: by.to_string() });
        let pending = self
            .thread(paused.thread)
            .and_then(|entry| entry.pending.clone());
        let text = match pending {
            Some(Pending::Ask {
                answer: Some(_), ..
            }) => self.end_turn(paused.thread, shell),
            Some(pending) => {
                let prompt = self.prompt_for(paused.thread);
                let (what, text) = match pending {
                    Pending::Step {
                        text, job: None, ..
                    } => (ToldKind::Step, text),
                    Pending::Step { text, .. } => (ToldKind::Spawn, text),
                    Pending::Ask { question, .. } => (ToldKind::Question, question),
                    Pending::Wait { .. } => (ToldKind::Wait, String::new()),
                    Pending::Sleep { .. } => (ToldKind::Sleep, String::new()),
                };
                self.emit(
                    paused.thread,
                    EventBody::Told {
                        what,
                        text,
                        prompt: prompt.clone(),
                    },
                );
                Some(prompt)
            }
            None => self.advance(paused.thread, shell),
        };
        Reply {
            text,
            thread: paused.thread,
            job: self
                .thread(paused.thread)
                .and_then(|entry| entry.job.clone()),
            ..Reply::default()
        }
    }

    /// Whether the run stops before an instruction a thread is about to run, stopping it if so.
    pub(crate) fn should_stop(&mut self, thread: usize, op: &Op) -> bool {
        if self.state.mode != Mode::Debug {
            return false;
        }
        let Some(frame) = self.top(thread) else {
            return false;
        };
        if frame.sleep_until_ms.is_some() {
            return false;
        }
        let point = StopPoint {
            thread,
            frame: frame.id,
            pc: frame.pc,
        };
        let place = Place {
            function: frame.function,
            pc: frame.pc,
        };
        if self.state.debug.skip.take() == Some(point) {
            return false;
        }
        let depth = self
            .thread(thread)
            .map_or(0, |entry| entry.list_stack.len());
        let is_entry = self
            .program
            .source_map
            .function(place.function)
            .is_some_and(|map| map.is_statement_entry(place.pc));
        let stepped = match self.state.debug.step {
            Some(StepMode::Step) if is_entry => Some(PauseReason::Step),
            Some(StepMode::Pause) if is_entry => Some(PauseReason::Pause),
            Some(StepMode::Next {
                thread: stepped,
                depth: start,
            }) if stepped == thread && depth <= start && is_entry => Some(PauseReason::Next),
            Some(StepMode::Finish {
                thread: stepped,
                depth: start,
            }) if stepped == thread && depth < start => Some(PauseReason::Finish),
            _ => None,
        };
        let is_ask = matches!(op, Op::Ask { .. });
        let hit = self
            .state
            .debug
            .list_breakpoints
            .iter_mut()
            .find(|breakpoint| match &breakpoint.target {
                BreakTarget::Line { .. } => breakpoint.list_places.contains(&place),
                BreakTarget::Ask => is_ask,
                BreakTarget::Event { .. } | BreakTarget::Watch { .. } => false,
            });
        let reason = match (stepped, hit) {
            (Some(reason), _) => Some(reason),
            (None, Some(breakpoint)) => {
                breakpoint.hits += 1;
                Some(PauseReason::Breakpoint { id: breakpoint.id })
            }
            (None, None) => None,
        };
        let Some(reason) = reason else {
            return false;
        };
        self.state.debug.step = None;
        self.pause(thread, reason);
        true
    }

    /// Ask for a stop after a write of a watched variable.
    pub(crate) fn note_watch(&mut self, name: &str) {
        if self.state.mode != Mode::Debug {
            return;
        }
        let watch = self
            .state
            .debug
            .list_breakpoints
            .iter_mut()
            .find(|breakpoint| {
                matches!(&breakpoint.target, BreakTarget::Watch { name: watched } if watched == name)
            });
        if let Some(breakpoint) = watch {
            breakpoint.hits += 1;
            self.state.debug.pause_request = Some(PauseReason::Watch {
                id: breakpoint.id,
                name: name.to_string(),
            });
        }
    }

    /// Stop before a handler's first instruction when an event breakpoint matches it.
    pub(crate) fn check_event_breakpoint(
        &mut self,
        thread: usize,
        handler: &Handler,
        subject: &str,
    ) {
        if self.state.mode != Mode::Debug {
            return;
        }
        let hit = self
            .state
            .debug
            .list_breakpoints
            .iter_mut()
            .find(|breakpoint| match &breakpoint.target {
                BreakTarget::Event { event, pattern } => {
                    *event == handler.event
                        && pattern.as_deref().is_none_or(|pattern| {
                            handler.pattern.as_deref() == Some(pattern)
                                || Glob::matches(
                                    pattern,
                                    subject,
                                    handler.event == HandlerEvent::Edit,
                                )
                        })
                }
                BreakTarget::Line { .. } | BreakTarget::Ask | BreakTarget::Watch { .. } => false,
            });
        if let Some(breakpoint) = hit {
            breakpoint.hits += 1;
            let id = breakpoint.id;
            self.pause(thread, PauseReason::Breakpoint { id });
        }
    }

    /// A breakpoint's target with its file named as the program's sources name it, the entry's
    /// when it names none; any other target as it is.
    ///
    /// # Errors
    ///
    /// [`RunError::NoFile`] or [`RunError::AmbiguousFile`] when the file names no source, or more
    /// than one.
    pub fn line_target(&self, target: &BreakTarget) -> Result<BreakTarget, RunError> {
        match target {
            BreakTarget::Line { line, file } => {
                let index = Machine::source_index(&self.program, file.as_deref())?;
                Ok(BreakTarget::Line {
                    line: *line,
                    file: Machine::source_name(&self.program, index),
                })
            }
            BreakTarget::Ask | BreakTarget::Event { .. } | BreakTarget::Watch { .. } => {
                Ok(target.clone())
            }
        }
    }

    /// The ids of the line breakpoints on a line target, its file named in full.
    fn breakpoints_at(&self, target: &BreakTarget) -> Vec<usize> {
        self.state
            .debug
            .list_breakpoints
            .iter()
            .filter(|breakpoint| {
                matches!(breakpoint.target, BreakTarget::Line { .. })
                    && self.line_target(&breakpoint.target).as_ref() == Ok(target)
            })
            .map(|breakpoint| breakpoint.id)
            .collect()
    }

    /// Where a breakpoint on a line stops: before the statements on it, or, on the line a task or
    /// handler is declared on, before its first statement, as it is entered.
    fn places_on_line(&self, file: usize, line: usize) -> Vec<Place> {
        let list_entered: Vec<Place> = self
            .program
            .source_map
            .list_functions
            .iter()
            .filter(|function_map| {
                function_map.span.start.line == line
                    && self
                        .program
                        .function(function_map.function)
                        .is_some_and(|function| function.file == file)
            })
            .filter_map(|function_map| {
                let statement = function_map.list_statements.first()?;
                let pc = statement.list_entries.first()?;
                Some(Place {
                    function: function_map.function,
                    pc: *pc,
                })
            })
            .collect();
        if !list_entered.is_empty() {
            return list_entered;
        }
        self.program
            .statements_on_file_line(file, line)
            .into_iter()
            .flat_map(|(function, statement)| {
                statement
                    .list_entries
                    .iter()
                    .map(move |pc| Place { function, pc: *pc })
            })
            .collect()
    }

    /// The thread and slot a variable of the innermost frame is read from.
    pub(crate) fn variable_slot(
        &self,
        name: &str,
        job: Option<&str>,
    ) -> Result<(usize, runa_bin::Slot), RunError> {
        let thread = self.thread_of_job(job)?;
        let frame = self.top(thread).ok_or(RunError::NothingRunning)?;
        let map_locals = self
            .program
            .source_map
            .function(frame.function)
            .map(|map| map.locals_at(frame.pc))
            .unwrap_or_default();
        map_locals
            .get(name)
            .map(|local| (thread, local.slot))
            .ok_or_else(|| RunError::NoVariable {
                name: name.to_string(),
            })
    }

    fn debugger_answer(
        &self,
        value: &serde_json::Value,
        job: Option<&str>,
    ) -> Result<AnswerValue, RunError> {
        let thread = self.thread_of_job(job)?;
        match self.question_of(thread, true) {
            Some(Pending::Ask { form, .. }) => {
                AnswerValue::from_json(value, form).ok_or_else(|| RunError::WrongForm {
                    wanted: Machine::form_name(form).to_string(),
                    hint: Machine::MACHINE_ANSWER_JSON_HINT.to_string(),
                })
            }
            _ => Err(RunError::NotWaitingOnAnswer),
        }
    }
}
