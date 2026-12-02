use crate::debug::{Breakpoint, PausedAt, StepMode};
use crate::error::RunError;
use crate::event::Event;
use crate::expression::ExpressionParser;
use crate::machine::Machine;
use crate::state::{
    Caller, Ending, Frame, Job, Mode, Pending, Place, PromptSource, QueuedHandler, RunStatus, Timer,
};
use crate::typed::Typed;
use runa_bin::{AgentField, Constant, Expr, FunctionId, InstructionId};
use runa_eval::{Budget, ConstantHost, Evaluator, Frame as Memory, Value};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A run as the debugger and `runa-rt status` show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Inspection {
    /// The run.
    pub run_id: String,
    /// The session it is in.
    pub session_id: Option<String>,
    /// The cookbook.
    pub cookbook: String,
    /// The program's entry file, as the runa-bin's `sources` name it: the file a place names no
    /// file for when it is told to the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// Use or debug.
    pub mode: Mode,
    /// The run's prompt, the words it started from; `None` while it waits for the session's first
    /// prompt.
    pub prompt: Option<String>,
    /// Where the prompt came from; `None` while the run waits for it.
    pub prompt_by: Option<PromptSource>,
    /// Where it stands.
    pub status: RunStatus,
    /// The last event's number.
    pub seq: u64,
    /// Each thread, the session's own agent first.
    #[serde(rename = "threads")]
    pub list_threads: Vec<ThreadView>,
    /// The breakpoints.
    #[serde(rename = "breakpoints")]
    pub list_breakpoints: Vec<Breakpoint>,
    /// How it is being stepped.
    pub step: Option<StepMode>,
    /// Where it is stopped.
    pub paused: Option<PausedAt>,
    /// The jobs.
    #[serde(rename = "jobs")]
    pub list_jobs: Vec<Job>,
    /// The timers `After` and `Every` set.
    #[serde(rename = "timers", default, skip_serializing_if = "Vec::is_empty")]
    pub list_timers: Vec<Timer>,
    /// Its latest events.
    #[serde(rename = "trace")]
    pub list_trace: Vec<Event>,
}

/// A thread as shown.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThreadView {
    /// Its id.
    pub id: usize,
    /// The job it runs, for a subagent's.
    pub job: Option<String>,
    /// Its frames, innermost last.
    #[serde(rename = "frames")]
    pub list_frames: Vec<FrameView>,
    /// What it waits on.
    pub pending: Option<Pending>,
    /// The handlers due.
    #[serde(rename = "queue")]
    pub list_queue: Vec<QueuedHandler>,
}

/// A frame as shown: where it is and its variables by name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameView {
    /// Its id.
    pub id: u64,
    /// Its function.
    pub function: FunctionId,
    /// The function's name.
    pub name: String,
    /// The instruction it is at: its next; the call, for a frame whose call runs the frame above
    /// it; the spawn, for one whose job runs in turn above it.
    pub pc: InstructionId,
    /// That instruction's line.
    pub line: usize,
    /// The file of the line, as the runa-bin's `sources` name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The variables that can be read there, with their values.
    #[serde(rename = "variables")]
    pub map_variables: BTreeMap<String, Constant>,
    /// Its error.
    pub error: String,
    /// What set a handler off.
    pub subject: String,
    /// How it is ending, once it is.
    pub ending: Option<Ending>,
}

impl Machine {
    /// How many of the latest events an inspection shows.
    pub const MACHINE_TRACE_SHOWN: usize = 300;

    /// The run as the debugger shows it.
    ///
    /// # Arguments
    ///
    /// * `list_recent` - the run's latest events, of which the last few are shown
    pub fn inspect(&self, list_recent: &[Event]) -> Inspection {
        let skipped = list_recent
            .len()
            .saturating_sub(Machine::MACHINE_TRACE_SHOWN);
        Inspection {
            run_id: self.state.run_id.clone(),
            session_id: self.state.session_id.clone(),
            cookbook: self.state.cookbook.clone(),
            entry: Machine::source_name(&self.program, 0),
            mode: self.state.mode,
            prompt: self.state.prompt.clone(),
            prompt_by: self.state.prompt_by,
            status: self.state.status.clone(),
            seq: self.state.seq,
            list_threads: self.thread_views(),
            list_breakpoints: self.state.debug.list_breakpoints.clone(),
            step: self.state.debug.step,
            paused: self.state.debug.paused.clone(),
            list_jobs: self.state.map_jobs.values().cloned().collect(),
            list_timers: self.state.map_timers.values().cloned().collect(),
            list_trace: list_recent[skipped..].to_vec(),
        }
    }

    /// Every thread as shown.
    pub fn thread_views(&self) -> Vec<ThreadView> {
        self.state
            .list_threads
            .iter()
            .map(|thread| ThreadView {
                id: thread.id,
                job: thread.job.clone(),
                list_frames: self.stack_views(&thread.list_stack),
                pending: thread.pending.clone(),
                list_queue: thread.list_queue.clone(),
            })
            .collect()
    }

    /// The frames of a thread, innermost first, as `backtrace` shows them.
    ///
    /// # Errors
    ///
    /// [`RunError::NoSuchJob`] when no subagent runs the job.
    pub fn backtrace(&self, job: Option<&str>) -> Result<Vec<FrameView>, RunError> {
        let thread = self.thread_of_job(job)?;
        Ok(self
            .thread(thread)
            .map(|entry| {
                let mut list_views = self.stack_views(&entry.list_stack);
                list_views.reverse();
                list_views
            })
            .unwrap_or_default())
    }

    /// A variable's value where a thread is: a local of its innermost frame, a global (the frame's
    /// module's first, then by its dotted name), `error`, `subject`, `prompt`, `agent.model` or
    /// `agent.harness`.
    ///
    /// # Errors
    ///
    /// [`RunError::NoVariable`] when nothing of that name is there.
    pub fn print(&self, name: &str, job: Option<&str>) -> Result<Constant, RunError> {
        self.evaluate_text(name, job).map_err(|error| match error {
            RunError::BadExpression { message }
                if message.starts_with(ExpressionParser::PARSER_NO_NAME) =>
            {
                RunError::NoVariable {
                    name: name.to_string(),
                }
            }
            other => other,
        })
    }

    /// Evaluate a Python expression where a thread is, as runa-eval evaluates the program's own,
    /// against a copy of its innermost frame, so nothing it does changes the run.
    ///
    /// # Errors
    ///
    /// [`RunError::BadExpression`] when the text is not an expression this reads, or names what is
    /// not there; [`RunError::Evaluation`] with the failure it raises.
    pub fn evaluate_text(&self, text: &str, job: Option<&str>) -> Result<Constant, RunError> {
        self.evaluate_at(text, None, job)
    }

    /// Evaluate a Python expression in a frame of the run, by its id, or with none named in the
    /// innermost frame of a job's thread, or the session's own agent's.
    ///
    /// # Errors
    ///
    /// As [`Machine::evaluate_text`], and [`RunError::NothingRunning`] for a frame not running.
    pub fn evaluate_at(
        &self,
        text: &str,
        frame_id: Option<u64>,
        job: Option<&str>,
    ) -> Result<Constant, RunError> {
        let frame = match frame_id {
            Some(frame_id) => Some(
                self.state
                    .list_threads
                    .iter()
                    .flat_map(|thread| thread.list_stack.iter())
                    .find(|frame| frame.id == frame_id)
                    .ok_or(RunError::NothingRunning)?,
            ),
            None => self.top(self.thread_of_job(job)?),
        };
        let resolve = |name: &str| self.resolve_name(frame, name);
        let expr = ExpressionParser::parse(text, &resolve)
            .map_err(|message| RunError::BadExpression { message })?;
        let mut memory = frame.map_or_else(|| Memory::new(0), |frame| frame.memory.clone());
        let mut host = self.frameless_host();
        if let Some(frame) = frame {
            host.subject.clone_from(&frame.subject);
            host.error.clone_from(&frame.error);
        }
        let mut budget = Budget::new();
        let mut evaluator = Evaluator::new(&mut memory, &mut host, &mut budget);
        let value = evaluator
            .eval(&expr)
            .map_err(|failure| RunError::Evaluation {
                kind: failure.kind.as_str().to_string(),
                message: failure.message,
            })?;
        Ok(evaluator.to_constant(&value))
    }

    /// Read a Python literal into a value, as the debugger sets a variable from one.
    ///
    /// # Errors
    ///
    /// [`RunError::BadExpression`] when the text is not a literal.
    pub fn parse_literal(text: &str) -> Result<Constant, RunError> {
        let not_literal = |message: String| RunError::BadExpression {
            message: format!("{} is not a Python literal: {message}", text.trim()),
        };
        let expr = ExpressionParser::parse_literal(text).map_err(|message| {
            if message.starts_with(ExpressionParser::PARSER_NO_NAME) {
                not_literal(format!(
                    "write text in quotes, as {}",
                    Evaluator::<ConstantHost<'_>>::repr_str(text.trim())
                ))
            } else {
                not_literal(message)
            }
        })?;
        Evaluator::<ConstantHost<'_>>::eval_constant(&expr, 0, &[])
            .map_err(|failure| not_literal(failure.message))
    }

    /// What a name reads where a frame is, as an expression.
    fn resolve_name(&self, frame: Option<&Frame>, name: &str) -> Option<Expr> {
        if let Some(frame) = frame {
            let local = self
                .program
                .source_map
                .function(frame.function)
                .and_then(|map| map.locals_at(frame.pc).get(name).map(|local| local.slot));
            if let Some(slot) = local {
                return Some(Expr::Slot { slot });
            }
        }
        match name {
            "error" => return Some(Expr::Error),
            "subject" => return Some(Expr::Subject),
            Machine::MACHINE_PROMPT_NAME => return Some(Expr::Prompt),
            "agent.model" => {
                return Some(Expr::Agent {
                    field: AgentField::Model,
                });
            }
            "agent.harness" => {
                return Some(Expr::Agent {
                    field: AgentField::Harness,
                });
            }
            _ => {}
        }
        let file = frame
            .and_then(|frame| self.program.function(frame.function))
            .map_or(0, |function| function.file);
        let list_globals = &self.program.list_globals;
        list_globals
            .iter()
            .position(|global| global.file == file && global.name == name)
            .or_else(|| {
                list_globals
                    .iter()
                    .position(|global| Machine::global_name(&self.program, global) == name)
            })
            .or_else(|| list_globals.iter().position(|global| global.name == name))
            .map(|index| Expr::Global {
                global: runa_bin::GlobalId(index),
            })
    }

    fn stack_views(&self, list_stack: &[Frame]) -> Vec<FrameView> {
        list_stack
            .iter()
            .enumerate()
            .map(|(index, frame)| {
                let is_past_spawn = list_stack
                    .get(index + 1)
                    .is_some_and(|above| matches!(above.caller, Caller::Job { .. }));
                let pc = if is_past_spawn {
                    InstructionId(frame.pc.0.saturating_sub(1))
                } else {
                    frame.pc
                };
                self.frame_view_at(frame, pc)
            })
            .collect()
    }

    /// A frame as shown at an instruction.
    fn frame_view_at(&self, frame: &Frame, pc: InstructionId) -> FrameView {
        let map_variables = self
            .program
            .source_map
            .function(frame.function)
            .map(|map| {
                let mut memory = frame.memory.clone();
                map.locals_at(pc)
                    .into_iter()
                    .filter_map(|(name, local)| {
                        let value = frame
                            .memory
                            .list_slots
                            .get(local.slot.0)
                            .cloned()
                            .flatten()?;
                        if matches!(value, Value::Cursor { .. }) {
                            return None;
                        }
                        Some((name.to_string(), Typed::constant_of(&mut memory, &value)))
                    })
                    .collect()
            })
            .unwrap_or_default();
        FrameView {
            id: frame.id,
            function: frame.function,
            name: self
                .program
                .function(frame.function)
                .map(|function| function.name.clone())
                .unwrap_or_default(),
            pc,
            line: self.line_of(Place {
                function: frame.function,
                pc,
            }),
            file: self.file_of(frame.function),
            map_variables,
            error: frame.error.clone(),
            subject: frame.subject.clone(),
            ending: frame.ending,
        }
    }
}
