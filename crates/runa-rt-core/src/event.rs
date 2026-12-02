use crate::debug::{Breakpoint, DebugCommand, PauseReason};
use crate::state::{Caller, EndHow, GivenAnswer, PromptSource, RunOptions, SlotValue};
use crate::windows::Window;
use runa_bin::{
    AskForm, Constant, Event as HandlerEvent, FunctionId, InstructionId, RegionId, RollRookCall,
    Slot, Span, WindowQuery,
};
use runa_eval::Failure;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One line of a run's event log: an input that moved the run, or an effect it had.
///
/// Every event carries its sequence number, the time of the input it came from, the thread it
/// happened in and, when a frame was running, where: the frame, the function, the instruction and
/// its span in the source.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// The event's number in its run, from 1, with no gaps.
    pub seq: u64,
    /// When the input it came from arrived, in milliseconds since the Unix epoch.
    pub at_ms: u64,
    /// The thread it happened in: 0 for the session's own agent, else a subagent's.
    pub thread: usize,
    /// Where in the program it happened, when a frame was running in that thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
    /// What happened.
    #[serde(flatten)]
    pub body: EventBody,
}

/// Where in the program an event happened: the frame running, its function, its instruction, that
/// instruction's span and the file the span is in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    /// The frame.
    pub frame: u64,
    /// Its function.
    pub function: FunctionId,
    /// Its instruction.
    pub pc: InstructionId,
    /// The instruction's span; `None` when the source map has none.
    pub span: Option<Span>,
    /// The file the function is written in, as the runa-bin's `sources` name it
    /// (`optimize/diagnose.runa`); `None` for source from a string, and in logs written before
    /// programs had many files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

/// What an event records.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventBody {
    /// An input from outside: a hook, an answer, a debugger command. Replaying the inputs in order
    /// gives the run back.
    Input {
        /// The input.
        input: Input,
    },
    /// Something handed to the agent.
    Told {
        /// What it is.
        what: ToldKind,
        /// The step, the question or the rules, as the program wrote them.
        text: String,
        /// Everything the agent was handed, notices and instructions included.
        prompt: String,
    },
    /// The agent ended the turn it was handed a step for.
    StepDone {
        /// The step.
        text: String,
    },
    /// A question was answered.
    Answered {
        /// The question.
        question: String,
        /// The form it takes.
        form: AskForm,
        /// The answer, its reason and who gave it.
        answer: GivenAnswer,
    },
    /// A question went unanswered for its last reminder.
    Unanswered {
        /// The question.
        question: String,
    },
    /// A command ran.
    Sh {
        /// The command, filled in.
        command: String,
        /// What it gave.
        result: ShResult,
    },
    /// A slot was written.
    SlotWritten {
        /// The frame.
        frame: u64,
        /// The slot.
        slot: Slot,
        /// The name the program reads it by, when it has one.
        name: Option<String>,
        /// The value written.
        value: Constant,
        /// What wrote it.
        by: WrittenBy,
    },
    /// A branch tested its condition.
    Branch {
        /// Whether the test held.
        holds: bool,
        /// Where the run went on.
        target: InstructionId,
    },
    /// A `for` loop began walking a value.
    LoopStarted {
        /// What it walks, as it was when the walk began.
        value: Constant,
    },
    /// A loop began a round, or found none left.
    LoopRound {
        /// The round begun, from 1; 0 when the loop is over.
        round: usize,
        /// A `for` loop's item for the round.
        item: Option<Constant>,
    },
    /// A frame was pushed.
    FramePushed {
        /// Its id.
        frame: u64,
        /// Its function.
        callee: FunctionId,
        /// The function's name.
        name: String,
        /// What pushed it.
        caller: Caller,
        /// The arguments in its first slots.
        #[serde(rename = "args")]
        list_args: Vec<Constant>,
        /// What set a handler off.
        subject: String,
    },
    /// A frame began to end.
    FrameEnding {
        /// The frame.
        frame: u64,
        /// Why.
        how: EndHow,
        /// Its error: the message of the failure it ends with, else empty.
        error: String,
        /// What it returned.
        result: Option<Constant>,
        /// The failure it ends with.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure: Option<Failure>,
    },
    /// A frame was popped.
    FramePopped {
        /// The frame.
        frame: u64,
        /// Its error.
        error: String,
        /// What it returned.
        result: Option<Constant>,
        /// The failure it ended with, which its caller raises again.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure: Option<Failure>,
    },
    /// A defer was kept.
    DeferKept {
        /// The frame keeping it.
        frame: u64,
        /// The region.
        region: RegionId,
        /// The captured slots.
        #[serde(rename = "values")]
        list_values: Vec<SlotValue>,
    },
    /// A kept defer began to run, its captured slots given back.
    DeferRun {
        /// The frame.
        frame: u64,
        /// The region.
        region: RegionId,
        /// The slots given back.
        #[serde(rename = "values")]
        list_values: Vec<SlotValue>,
    },
    /// `warn` noted a warning.
    Warned {
        /// The warning.
        text: String,
    },
    /// Something went wrong as an instruction ran; the frame ends with it as its error.
    RuntimeError {
        /// What went wrong.
        message: String,
    },
    /// An event queued a handler.
    HandlerQueued {
        /// The handler's index in the program's handlers.
        handler: usize,
        /// Its name, its `def`'s.
        #[serde(default)]
        name: String,
        /// Its event.
        event: HandlerEvent,
        /// What set it off.
        subject: String,
    },
    /// A handler's condition did not hold; its frame was left.
    HandlerDeclined {
        /// The handler.
        handler: usize,
        /// Its name, its `def`'s.
        #[serde(default)]
        name: String,
        /// Its frame.
        frame: u64,
    },
    /// A job was started.
    JobSpawned {
        /// Its id.
        job: String,
        /// The task.
        task: FunctionId,
        /// The task's name.
        name: String,
        /// Whether it runs in turn, in the thread that started it.
        is_in_turn: bool,
    },
    /// A subagent took a job.
    JobAttached {
        /// The job.
        job: String,
        /// The subagent.
        agent_id: String,
    },
    /// A job ended.
    JobDone {
        /// The job.
        job: String,
        /// What its task returned.
        result: Option<Constant>,
        /// Why it failed; empty when it did not.
        error: String,
        /// The failure it ended with.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure: Option<Failure>,
    },
    /// A job that returned nothing took its subagent's last reply as its result.
    JobResult {
        /// The job.
        job: String,
        /// The reply.
        result: Constant,
    },
    /// A thread began waiting for jobs.
    Waiting {
        /// The jobs not done.
        #[serde(rename = "jobs")]
        list_jobs: Vec<String>,
    },
    /// The jobs a thread waited for are done.
    Joined {
        /// The jobs.
        #[serde(rename = "jobs")]
        list_jobs: Vec<String>,
    },
    /// The run stopped.
    Paused {
        /// Why.
        reason: PauseReason,
    },
    /// The run went on from a stop.
    Resumed {
        /// The command that moved it on.
        by: String,
    },
    /// A breakpoint was set.
    BreakpointSet {
        /// The breakpoint.
        breakpoint: Breakpoint,
    },
    /// A breakpoint was cleared.
    BreakpointCleared {
        /// Its id.
        id: usize,
    },
    /// Nothing is left to run until a handler is set off again.
    Finished,
    /// The run gave up.
    RunFailed {
        /// Why.
        error: String,
    },
    /// The run's prompt was set: from the session's first prompt, by the debugger, or empty as the
    /// run began with none.
    PromptSet {
        /// The prompt.
        prompt: String,
        /// Where it came from.
        by: PromptSource,
    },
    /// `print` wrote a line to the trace.
    Printed {
        /// The line.
        text: String,
    },
    /// The window host found windows for a window query.
    WindowsFound {
        /// Which query.
        query: WindowQuery,
        /// The app asked about.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        app: Option<String>,
        /// The text the title was to contain.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// The windows found, in the host's order.
        #[serde(rename = "windows")]
        list_windows: Vec<Window>,
    },
    /// RollRook answered a call of `rollrook`, or the call failed: where RollRook is not, when it
    /// could not do it, or when the user declined to answer.
    #[serde(rename = "rollrook_called")]
    RollRookCalled {
        /// The function called.
        call: RollRookCall,
        /// Its arguments, by parameter, as the call read them.
        #[serde(rename = "args")]
        map_args: BTreeMap<String, Constant>,
        /// What it gave the program; left out when it failed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<Constant>,
        /// Why it failed, the message of the failure raised; left out when it gave an answer.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure: Option<String>,
    },
    /// A failure was raised at the instruction.
    Raised {
        /// The failure.
        failure: Failure,
    },
    /// A try region of the frame caught the failure just raised.
    Caught {
        /// Where the run went on.
        target: InstructionId,
    },
    /// A failure escaped a defer region; the frame's next defer runs.
    DeferFailed {
        /// The frame.
        frame: u64,
        /// The region.
        region: RegionId,
        /// The failure.
        failure: Failure,
    },
    /// `After` or `Every` set a timer.
    TimerSet {
        /// Its id.
        timer: String,
        /// The task it runs.
        task: FunctionId,
        /// The task's name.
        name: String,
        /// The arguments, copied as it was set.
        #[serde(rename = "args")]
        list_args: Vec<Constant>,
        /// For `Every`, the interval in milliseconds; `None` for `After`.
        every_ms: Option<u64>,
        /// When it first comes due, in milliseconds since the Unix epoch.
        due_ms: u64,
    },
    /// A timer came due, and its task was queued to run in the session's agent.
    TimerFired {
        /// The timer.
        timer: String,
        /// The task's name.
        name: String,
        /// When it was due.
        due_ms: u64,
        /// For `Every`, when it comes due next; `None` once it runs no more.
        next_ms: Option<u64>,
        /// The line of the `After` or `Every` that set it.
        line: usize,
        /// The file of that line, as the runa-bin's `sources` name it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
    },
    /// A timer came due while its last firing was still queued or running, and was skipped.
    TimerSkipped {
        /// The timer.
        timer: String,
        /// The task's name.
        name: String,
        /// When it was due.
        due_ms: u64,
        /// For `Every`, when it comes due next; `None` once it runs no more.
        next_ms: Option<u64>,
        /// The line of the `After` or `Every` that set it.
        line: usize,
        /// The file of that line.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
    },
    /// `Cancel` stopped a timer that was still to come due.
    TimerCancelled {
        /// The timer.
        timer: String,
        /// The task's name.
        name: String,
        /// The line of the `After` or `Every` that set it.
        line: usize,
        /// The file of that line.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
    },
    /// A frame began to sleep.
    Sleeping {
        /// The frame.
        frame: u64,
        /// When it wakes, in milliseconds since the Unix epoch.
        until_ms: u64,
    },
    /// A sleeping frame woke.
    Woke {
        /// The frame.
        frame: u64,
    },
    /// The run was stopped from outside; it runs nothing more.
    RunStopped,
}

/// What was handed to the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToldKind {
    /// A `do`.
    Step,
    /// An `ask`.
    Question,
    /// An `ask` again, unanswered.
    Reminder,
    /// To wait for subagents.
    Wait,
    /// To hold the turn while the program waits on the clock.
    Sleep,
    /// To start a subagent for a job.
    Spawn,
    /// The standing rules, or what changed in them, as a turn began.
    Rules,
    /// The run's prompt, which the program does not read itself, or that the cookbook takes the
    /// prompt just given as its own and leads from it.
    Prompt,
}

/// What wrote a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WrittenBy {
    /// An instruction of the program.
    Program,
    /// A task's return, through `call`.
    Call,
    /// The debugger, or a fork.
    Debugger,
}

/// What a command gave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShResult {
    /// Whether it exited 0.
    pub ok: bool,
    /// What it printed, its standard output then its standard error, cut to its last characters.
    pub out: String,
    /// Its exit status; -1 when it timed out or could not start.
    pub code: i32,
    /// How long it ran, in milliseconds.
    pub duration_ms: u64,
}

/// An input from outside the run: what replaying a log feeds the run again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Input {
    /// The run starts: the start task and the `on start` handlers are due.
    Start {
        /// What the run is started with.
        options: Box<RunOptions>,
    },
    /// A hook said which harness and model the agent runs.
    Harness {
        /// The harness.
        harness: Option<String>,
        /// The model.
        model: Option<String>,
    },
    /// A turn began: the session started, or the user's prompt arrived.
    Context {
        /// Whether the session started, or started over, as after its context was compacted.
        is_session_start: bool,
        /// The user's prompt, for a prompt.
        prompt: Option<String>,
    },
    /// The agent, or a subagent, called a tool.
    Tool {
        /// The tool, as the harness names it.
        tool_name: String,
        /// What it was called with.
        tool_input: serde_json::Value,
        /// The subagent that called it, when one did.
        agent_id: Option<String>,
    },
    /// The session's own agent ended a turn.
    TurnEnded {
        /// The tokens the turn used, when the harness says.
        tokens: Option<u64>,
    },
    /// A subagent ended a turn.
    SubagentTurnEnded(SubagentTurn),
    /// The agent answered a question.
    Answer {
        /// The job the question is from; `None` for the session's own agent.
        job: Option<String>,
        /// The answer.
        answer: GivenAnswer,
    },
    /// A debugger command that changes the run.
    Debug {
        /// The command.
        command: DebugCommand,
    },
    /// Go on from where a fork stopped the run.
    Resume,
    /// Time has passed: timers come due are queued, and a thread waiting on the clock between its
    /// agent's turns goes on.
    Tick {
        /// The job whose thread goes on; `None` for the session's own agent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job: Option<String>,
    },
    /// A thread waiting on the clock further off than a hook waits hands its agent the wait to
    /// hold, its turn ending when the time comes.
    Hold {
        /// The job whose thread it is; `None` for the session's own agent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job: Option<String>,
    },
    /// Stop the run: it runs nothing more, and its timers are dropped.
    Stop,
    /// rook gave up waking the session's idle agent for a time come due, after several tries.
    WakeMissed {
        /// The time it tried to wake the agent for, in milliseconds since the Unix epoch.
        due_ms: u64,
        /// How many times it tried.
        tries: u32,
    },
}

/// A subagent's turn ending.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentTurn {
    /// The subagent.
    pub agent_id: String,
    /// The job its prompt names, found in its transcript, the first time.
    pub job: Option<String>,
    /// Its last reply.
    pub last_message: String,
}

/// Where a fork came from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ForkOrigin {
    /// The run forked.
    pub parent_run: String,
    /// The event of the parent's the fork is made at.
    pub parent_seq: u64,
    /// The event after which the fork stops, to be changed and moved on; `None` for a fork at an
    /// answer, which needs no stop.
    pub pause_at: Option<u64>,
    /// What the fork changes.
    pub change: ForkChange,
}

/// What a fork changes from its parent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ForkChange {
    /// Nothing: a copy, stopped and moved on at its point.
    Nothing,
    /// The answer given at the point, replaced.
    Answer {
        /// The new answer, as JSON.
        value: serde_json::Value,
        /// Its reason.
        why: String,
    },
    /// A variable's value at the point.
    Variable {
        /// The variable.
        name: String,
        /// The new value, as a Python literal.
        value: String,
        /// The job whose thread it is in; `None` for the session's own agent.
        job: Option<String>,
    },
}

impl Event {
    /// The input this event records, when it records one.
    pub fn input(&self) -> Option<&Input> {
        match &self.body {
            EventBody::Input { input } => Some(input),
            _ => None,
        }
    }

    /// The line the event happened on, when it happened in a frame.
    pub fn line(&self) -> Option<usize> {
        self.location
            .as_ref()
            .and_then(|location| location.span)
            .map(|span| span.start.line)
    }

    /// The file of the line the event happened on, when it happened in a frame of a named file.
    pub fn file(&self) -> Option<&str> {
        self.location
            .as_ref()
            .and_then(|location| location.file.as_deref())
    }
}
