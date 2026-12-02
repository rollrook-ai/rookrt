//! runa-rt-core, the Runa runtime's core: an interpreter over runa-bin that runs a cookbook's
//! program between a code agent's turns. Every run is an append-only event log: its inputs (hooks,
//! answers, debugger commands) and every effect they had, from which the run's state, and the
//! context at any point of it, can be rebuilt; a run can be forked at a point with a different
//! answer or variable, and two runs compared; and the agent's own context window and memory at a
//! point read from its harness's transcript and files, or a copy of the agent asked about them.

mod agent;
mod ask;
mod dataflow;
mod debug;
mod diff;
mod error;
mod eval;
mod event;
mod exec;
mod expression;
mod fork;
mod glob;
mod host;
mod machine;
mod memory;
mod prompt;
mod replay;
mod rollrook;
mod run_prompt;
mod shell;
mod state;
mod store;
mod timer;
mod transcript;
mod typed;
mod view;
mod windows;

pub use agent::{AgentContext, AgentHarness, AgentQuery, AgentRecord};
pub use ask::{AgentAnswer, AgentAsk, AskError};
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
pub use expression::ExpressionParser;
pub use fork::{ForkRequest, Forked};
pub use glob::Glob;
pub use machine::{Env, Machine, Reply};
pub use memory::{AgentMemory, MemoryFile, SkillInfo};
pub use replay::{Replay, ReplayError};
pub use rollrook::{
    RecordedRollRook, RollRookClient, RollRookHost, RollRookRequest, RollRookSender,
};
pub use runa_bin::Constant;
pub use runa_eval::Failure;
pub use shell::{RecordedShell, ScriptedShell, Shell, SystemShell};
pub use state::{
    AnswerValue, AnsweredBy, Caller, EndHow, EndStage, Ending, Frame, GivenAnswer, Job, JobStatus,
    KeptDefer, Mode, Pending, Place, PromptSource, QueuedHandler, RunOptions, RunState, RunStatus,
    SlotValue, Thread, Timer, TimerStatus,
};
pub use store::{OpenRun, RunStore, StoreError};
pub use transcript::{AgentEntry, EntryRole, Transcript};
pub use typed::Typed;
pub use view::{FrameView, Inspection, ThreadView};
pub use windows::{RecordedWindows, Window, WindowHost, WindowPick};
