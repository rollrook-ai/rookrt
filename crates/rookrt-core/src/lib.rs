//! rookrt-core, the RookLang runtime's core: an interpreter over rookbin that runs a playbook's
//! program between a code agent's turns. Every run is an append-only event log: its inputs (hooks,
//! answers, debugger commands) and every effect they had, from which the run's state, and the
//! context at any point of it, can be rebuilt; a run can be forked at a point with a different
//! answer or variable, and two runs compared.

mod dataflow;
mod debug;
mod diff;
mod error;
mod eval;
mod event;
mod exec;
mod fork;
mod glob;
mod machine;
mod prompt;
mod replay;
mod shell;
mod state;
mod store;
mod value;
mod view;

pub use dataflow::{
    AnswerRecord, CommandRecord, Context, DataFlow, FlowError, NoteRecord, Point, Sequenced,
    ToldRecord,
};
pub use debug::{
    BreakTarget, Breakpoint, DebugCommand, DebugState, PauseReason, PausedAt, StepMode, StopPoint,
};
pub use diff::{Divergence, RunDiff, Sides, VariableDiff};
pub use error::RunError;
pub use event::{
    Event, EventBody, ForkChange, ForkOrigin, Input, Location, ShResult, SubagentTurn, ToldKind,
    WrittenBy,
};
pub use fork::{ForkRequest, Forked};
pub use glob::Glob;
pub use machine::{Env, Machine, Reply};
pub use replay::{Replay, ReplayError};
pub use shell::{RecordedShell, ScriptedShell, Shell, SystemShell};
pub use state::{
    AnswerValue, AnsweredBy, Caller, EndHow, EndStage, Ending, Frame, GivenAnswer, Job, JobStatus,
    KeptDefer, Mode, Pending, Place, QueuedHandler, RunOptions, RunState, RunStatus, SlotValue,
    Thread,
};
pub use store::{OpenRun, RunStore, StoreError};
pub use value::{JobView, Value};
pub use view::{FrameView, Inspection, ThreadView};
