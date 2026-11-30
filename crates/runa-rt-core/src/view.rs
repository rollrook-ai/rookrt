use crate::debug::{Breakpoint, PausedAt, StepMode};
use crate::error::RunError;
use crate::event::Event;
use crate::machine::Machine;
use crate::state::{
    Caller, Ending, Frame, Job, Mode, Pending, Place, PromptSource, QueuedHandler, RunStatus,
};
use crate::value::Value;
use runa_bin::{AgentField, FunctionId, InstructionId};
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
    /// The instruction it is at: its next, or, for a frame that started the one above it with a
    /// `run` or a job run in turn, that call.
    pub pc: InstructionId,
    /// That instruction's line.
    pub line: usize,
    /// The file of the line, as the runa-bin's `sources` name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The variables that can be read there, with their values.
    #[serde(rename = "variables")]
    pub map_variables: BTreeMap<String, Value>,
    /// Its error.
    pub error: String,
    /// What set a handler off.
    pub subject: String,
    /// How it is ending, once it is.
    pub ending: Option<Ending>,
}

impl Machine {
    /// How many of the latest events an inspection shows.
    pub const MACHINE_TRACE_SHOWN: usize = 40;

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

    /// The value of a name where a thread is: a variable of its innermost frame, a global (of the
    /// frame's own module by its bare name, of another by `module.name`), `error`, `subject`,
    /// `prompt`, `agent.model` or `agent.harness`.
    ///
    /// # Errors
    ///
    /// [`RunError::NoVariable`] when nothing of that name can be read there, and
    /// [`RunError::NoSuchJob`] when no subagent runs the job.
    pub fn print(&self, name: &str, job: Option<&str>) -> Result<Value, RunError> {
        let thread = self.thread_of_job(job)?;
        let frame = self.top(thread);
        if let Some(frame) = frame {
            let view = self.frame_view(frame);
            if let Some(value) = view.map_variables.get(name) {
                return Ok(value.clone());
            }
        }
        let file = frame
            .and_then(|frame| self.program.function(frame.function))
            .map_or(0, |function| function.file);
        let list_globals = &self.program.list_globals;
        if let Some(global) = list_globals
            .iter()
            .find(|global| global.file == file && global.name == name)
            .or_else(|| {
                list_globals
                    .iter()
                    .find(|global| Machine::global_name(&self.program, global) == name)
            })
            .or_else(|| list_globals.iter().find(|global| global.name == name))
        {
            return Ok(Machine::global_value(&global.value));
        }
        let agent = |field: AgentField| match field {
            AgentField::Model => self.state.model.clone().unwrap_or_default(),
            AgentField::Harness => self.state.harness.clone().unwrap_or_default(),
        };
        match name {
            "error" => Ok(Value::text(
                frame.map(|frame| frame.error.as_str()).unwrap_or_default(),
            )),
            "subject" => Ok(Value::text(
                frame
                    .map(|frame| frame.subject.as_str())
                    .unwrap_or_default(),
            )),
            Machine::MACHINE_PROMPT_NAME => Ok(Value::text(self.prompt_text())),
            "agent.model" => Ok(Value::text(&agent(AgentField::Model))),
            "agent.harness" => Ok(Value::text(&agent(AgentField::Harness))),
            _ => Err(RunError::NoVariable {
                name: name.to_string(),
            }),
        }
    }

    /// A stack's frames as shown, innermost last: the innermost where it is, and each below it at
    /// the call that started the frame above, whose instruction it has stepped past.
    fn stack_views(&self, list_stack: &[Frame]) -> Vec<FrameView> {
        list_stack
            .iter()
            .enumerate()
            .map(|(index, frame)| {
                let is_at_call = list_stack.get(index + 1).is_some_and(|above| {
                    matches!(above.caller, Caller::Call { .. } | Caller::Job { .. })
                });
                let pc = if is_at_call {
                    InstructionId(frame.pc.0.saturating_sub(1))
                } else {
                    frame.pc
                };
                self.frame_view_at(frame, pc)
            })
            .collect()
    }

    /// A frame as shown, where it is.
    pub(crate) fn frame_view(&self, frame: &Frame) -> FrameView {
        self.frame_view_at(frame, frame.pc)
    }

    /// A frame as shown at an instruction.
    fn frame_view_at(&self, frame: &Frame, pc: InstructionId) -> FrameView {
        let map_variables = self
            .program
            .source_map
            .function(frame.function)
            .map(|map| {
                map.locals_at(pc)
                    .into_iter()
                    .filter_map(|(name, local)| {
                        frame
                            .list_slots
                            .get(local.slot.0)
                            .cloned()
                            .flatten()
                            .map(|value| (name.to_string(), value))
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
