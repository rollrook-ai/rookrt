use crate::RunError;
use crate::event::{Event, EventBody, Input, Location, ShResult, ToldKind};
use crate::machine::Machine;
use crate::replay::{Replay, ReplayError};
use crate::state::{GivenAnswer, Place, RunOptions, RunStatus};
use crate::value::Value;
use crate::view::ThreadView;
use runa_bin::{AskForm, RunaBin};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A run's data flow: its program and its event log, read for the context at any point of it.
pub struct DataFlow<'a> {
    pub(crate) program: &'a RunaBin,
    pub(crate) list_events: &'a [Event],
}

/// A point in a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Point {
    /// Just after the event of a sequence number.
    Seq {
        /// The event.
        seq: u64,
    },
    /// Just after the `hit`-th event, from 1, that happened at an instruction.
    Place {
        /// The instruction.
        place: Place,
        /// Which time the run was there.
        hit: usize,
    },
    /// After the last event.
    End,
}

/// What a run knew and had done at a point: every frame's variables, the globals, what the agent
/// had been told, the answers it gave with their reasons, the commands run with what they printed,
/// and the warnings and errors so far.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Context {
    /// The run.
    pub run_id: String,
    /// The program's entry file, as the runa-bin's `sources` name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// The event the point is just after.
    pub seq: u64,
    /// When that event's input arrived.
    pub at_ms: u64,
    /// Where the run stood.
    pub status: RunStatus,
    /// Where that event happened.
    pub location: Option<Location>,
    /// The line it happened on.
    pub line: Option<usize>,
    /// The file of the line, as the runa-bin's `sources` name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Each thread's frames, with their variables, and what it waited on.
    #[serde(rename = "threads")]
    pub list_threads: Vec<ThreadView>,
    /// The globals, by name; a global of a module other than the entry by its module's name, a
    /// `.` and its own (`optimize.diagnose.threshold`).
    #[serde(rename = "globals")]
    pub map_globals: BTreeMap<String, Value>,
    /// The harness the agent ran in.
    pub harness: Option<String>,
    /// The model it ran on.
    pub model: Option<String>,
    /// Everything handed to the agent, in order.
    #[serde(rename = "told")]
    pub list_told: Vec<ToldRecord>,
    /// The answers given, in order.
    #[serde(rename = "answers")]
    pub list_answers: Vec<AnswerRecord>,
    /// The commands run, in order.
    #[serde(rename = "commands")]
    pub list_commands: Vec<CommandRecord>,
    /// The warnings `warn` noted.
    #[serde(rename = "warnings")]
    pub list_warnings: Vec<NoteRecord>,
    /// The reasons of `fail`, and the runtime errors.
    #[serde(rename = "errors")]
    pub list_errors: Vec<NoteRecord>,
}

/// Something handed to the agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToldRecord {
    /// Its event.
    pub seq: u64,
    /// The thread.
    pub thread: usize,
    /// Its line.
    pub line: Option<usize>,
    /// The file of the line, as the runa-bin's `sources` name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// What it was.
    pub what: ToldKind,
    /// The step, question or rules as written.
    pub text: String,
    /// All the agent was handed.
    pub prompt: String,
}

/// An answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnswerRecord {
    /// Its event.
    pub seq: u64,
    /// The thread.
    pub thread: usize,
    /// The question's line.
    pub line: Option<usize>,
    /// The file of the line, as the runa-bin's `sources` name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The question.
    pub question: String,
    /// Its form.
    pub form: AskForm,
    /// The answer, its reason and who gave it.
    pub answer: GivenAnswer,
}

/// A command run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandRecord {
    /// Its event.
    pub seq: u64,
    /// The thread.
    pub thread: usize,
    /// Its line.
    pub line: Option<usize>,
    /// The file of the line, as the runa-bin's `sources` name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The command.
    pub command: String,
    /// What it gave.
    pub result: ShResult,
}

/// A warning or an error.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteRecord {
    /// Its event.
    pub seq: u64,
    /// The thread.
    pub thread: usize,
    /// Its line.
    pub line: Option<usize>,
    /// The file of the line, as the runa-bin's `sources` name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// What it says.
    pub text: String,
}

/// A record of the data flow, placed in its run by the event it came from.
pub trait Sequenced {
    /// The event the record came from.
    fn seq(&self) -> u64;
}

impl Sequenced for ToldRecord {
    fn seq(&self) -> u64 {
        self.seq
    }
}

impl Sequenced for AnswerRecord {
    fn seq(&self) -> u64 {
        self.seq
    }
}

impl Sequenced for CommandRecord {
    fn seq(&self) -> u64 {
        self.seq
    }
}

impl Sequenced for NoteRecord {
    fn seq(&self) -> u64 {
        self.seq
    }
}

/// Why the data flow could not be read.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum FlowError {
    /// The point is not in the run.
    #[error("the run has no point {0}")]
    NoPoint(String),
    /// A fork at an event that is not an answer, with an answer to put in its place.
    #[error("event {seq} is not an answer")]
    NotAnAnswer {
        /// The event.
        seq: u64,
    },
    /// A job the run does not have.
    #[error("the run has no job {0}")]
    NoJob(String),
    /// The log does not replay.
    #[error("{0}")]
    Replay(#[from] ReplayError),
    /// The fork's change was refused.
    #[error("the fork's change was refused: {0}")]
    Refused(#[from] RunError),
}

impl<'a> DataFlow<'a> {
    /// The data flow of a run's log.
    pub fn new(program: &'a RunaBin, list_events: &'a [Event]) -> DataFlow<'a> {
        DataFlow {
            program,
            list_events,
        }
    }

    /// The run's id, from its start.
    pub fn run_id(&self) -> String {
        self.options()
            .map(|options| options.run_id)
            .unwrap_or_default()
    }

    /// What the run was started with.
    pub(crate) fn options(&self) -> Option<RunOptions> {
        match self.list_events.first().and_then(Event::input) {
            Some(Input::Start { options }) => Some(options.as_ref().clone()),
            _ => None,
        }
    }

    /// The event a point is just after.
    ///
    /// # Errors
    ///
    /// [`FlowError::NoPoint`] when the run never got there.
    pub fn resolve(&self, point: Point) -> Result<u64, FlowError> {
        let last = self.list_events.last().map_or(0, |event| event.seq);
        match point {
            Point::End => Ok(last),
            Point::Seq { seq } if seq >= 1 && seq <= last => Ok(seq),
            Point::Seq { seq } => Err(FlowError::NoPoint(format!("at event {seq}"))),
            Point::Place { place, hit } => self
                .list_events
                .iter()
                .filter(|event| {
                    event.location.as_ref().is_some_and(|location| {
                        location.function == place.function && location.pc == place.pc
                    })
                })
                .nth(hit.saturating_sub(1))
                .map(|event| event.seq)
                .ok_or_else(|| {
                    FlowError::NoPoint(format!(
                        "at instruction {} of function {}, time {hit}",
                        place.pc.0, place.function.0
                    ))
                }),
        }
    }

    /// The context at a point.
    ///
    /// # Errors
    ///
    /// [`FlowError::NoPoint`] when the run never got there, [`FlowError::Replay`] when its log does
    /// not replay.
    pub fn context_at(&self, point: Point) -> Result<Context, FlowError> {
        let seq = self.resolve(point)?;
        let machine = Replay::new(self.program, self.list_events).rebuild_to(Some(seq))?;
        Ok(self.context_of(&machine, seq))
    }

    pub(crate) fn context_of(&self, machine: &Machine, seq: u64) -> Context {
        let state = machine.state();
        let event = self.list_events.iter().find(|event| event.seq == seq);
        let mut context = Context {
            run_id: state.run_id.clone(),
            entry: Machine::source_name(self.program, 0),
            seq,
            at_ms: event.map_or(0, |event| event.at_ms),
            status: state.status.clone(),
            location: event.and_then(|event| event.location.clone()),
            line: event.and_then(Event::line),
            file: event.and_then(Event::file).map(str::to_string),
            list_threads: machine.thread_views(),
            map_globals: self
                .program
                .list_globals
                .iter()
                .map(|global| {
                    (
                        Machine::global_name(self.program, global),
                        Machine::global_value(&global.value),
                    )
                })
                .collect(),
            harness: state.harness.clone(),
            model: state.model.clone(),
            list_told: Vec::new(),
            list_answers: Vec::new(),
            list_commands: Vec::new(),
            list_warnings: Vec::new(),
            list_errors: Vec::new(),
        };
        for event in self.list_events.iter().filter(|event| event.seq <= seq) {
            let line = event.line();
            let file = event.file().map(str::to_string);
            let note = |text: &str| NoteRecord {
                seq: event.seq,
                thread: event.thread,
                line,
                file: file.clone(),
                text: text.to_string(),
            };
            match &event.body {
                EventBody::Told { what, text, prompt } => context.list_told.push(ToldRecord {
                    seq: event.seq,
                    thread: event.thread,
                    line,
                    file: file.clone(),
                    what: *what,
                    text: text.clone(),
                    prompt: prompt.clone(),
                }),
                EventBody::Answered {
                    question,
                    form,
                    answer,
                } => context.list_answers.push(AnswerRecord {
                    seq: event.seq,
                    thread: event.thread,
                    line,
                    file: file.clone(),
                    question: question.clone(),
                    form: *form,
                    answer: answer.clone(),
                }),
                EventBody::Sh { command, result } => context.list_commands.push(CommandRecord {
                    seq: event.seq,
                    thread: event.thread,
                    line,
                    file: file.clone(),
                    command: command.clone(),
                    result: result.clone(),
                }),
                EventBody::Warned { text } => context.list_warnings.push(note(text)),
                EventBody::RuntimeError { message } => context.list_errors.push(note(message)),
                EventBody::FrameEnding { error, how, .. }
                    if *how == crate::state::EndHow::Failed =>
                {
                    context.list_errors.push(note(error));
                }
                EventBody::RunFailed { error } => context.list_errors.push(note(error)),
                _ => {}
            }
        }
        context
    }
}
