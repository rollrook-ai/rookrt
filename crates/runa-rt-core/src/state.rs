use crate::debug::DebugState;
use crate::event::ForkOrigin;
use crate::windows::{Window, WindowPick};
use runa_bin::{AskForm, Constant, FunctionId, InstructionId, RegionId, Slot};
use runa_eval::{Failure, Frame as Memory};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A run's whole state at a point where nothing is running: what `state.json` holds, and what
/// replaying the run's event log against its runa-bin gives back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunState {
    /// Always `runa-rt-state`.
    pub format: String,
    /// The snapshot format's version, [`RunState::STATE_VERSION`].
    pub version: u32,
    /// The run's id.
    pub run_id: String,
    /// The session the run is in; `None` for a run no session drives, as a fork before it is given
    /// one.
    pub session_id: Option<String>,
    /// The cookbook the program is.
    pub cookbook: String,
    /// The directory the program's commands run in, and edits are relative to.
    pub project: String,
    /// The hash of the runa-bin's sources, as [`crate::Machine::program_hash`] joins them; a state is
    /// not resumed against another.
    pub program_hash: String,
    /// Whether the run runs under the debugger.
    pub mode: Mode,
    /// The harness the agent runs in, `claude` or `codex`, once a hook has said.
    pub harness: Option<String>,
    /// The model the agent runs on, once a hook has said.
    pub model: Option<String>,
    /// Where the run stands.
    pub status: RunStatus,
    /// The sequence number of the last event the run wrote.
    pub seq: u64,
    /// The agents running the program: the session's own agent first, then a subagent per job.
    #[serde(rename = "threads")]
    pub list_threads: Vec<Thread>,
    /// The jobs started by `spawn`, by id.
    #[serde(rename = "jobs")]
    pub map_jobs: BTreeMap<String, Job>,
    /// How many jobs the run has started, for the next job's id.
    pub job_count: usize,
    /// The timers `After` and `Every` set, by id.
    #[serde(rename = "timers", default, skip_serializing_if = "BTreeMap::is_empty")]
    pub map_timers: BTreeMap<String, Timer>,
    /// How many timers the run has set, for the next timer's id.
    #[serde(default)]
    pub timer_count: usize,
    /// How many frames the run has pushed, for the next frame's id.
    pub frame_count: u64,
    /// Whether the agent has been told the program's rules this session.
    pub is_ruled: bool,
    /// Whether `on idle` has fired since the user's last prompt.
    pub is_idle_fired: bool,
    /// The run's prompt, the words it was started with, which the program reads as `prompt`; `None`
    /// while the run waits for the session's first prompt to take as its own.
    #[serde(default)]
    pub prompt: Option<String>,
    /// Where the prompt came from; `None` while the run waits for it.
    #[serde(default)]
    pub prompt_by: Option<PromptSource>,
    /// Whether the agent has the prompt: told it, or given it as its own first message.
    #[serde(default)]
    pub is_prompt_told: bool,
    /// Whether the run has begun running instructions, after which its prompt is fixed.
    #[serde(default)]
    pub is_begun: bool,
    /// Breakpoints, stepping and what a pause stopped at.
    pub debug: DebugState,
}

/// Where a run's prompt came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptSource {
    /// Given as the run started: `runa-rt run start --prompt`, or `RUNA_RT_PROMPT` from a spawn.
    Launch,
    /// The first prompt the session's user submitted before the run began.
    FirstPrompt,
    /// Set by the debugger before the run began.
    Debugger,
    /// None was given before the run began: the prompt is empty.
    None,
}

/// Whether a run runs under the debugger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Carried through by the runtime; the debugger only looks.
    Use,
    /// Under the debugger: breakpoints stop it, and the debugger may change it.
    Debug,
}

/// Where a run stands, as its session's own agent sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RunStatus {
    /// Started, and moving on at the agent's next turn.
    Running,
    /// Waiting on the agent: a step to do, a question to answer, or jobs to wait for.
    Waiting,
    /// Waiting on the clock, with nothing for the agent until then: a task of the session's agent
    /// sleeps, or the program has nothing left to run but a timer that has not come due.
    Sleeping {
        /// When the first of them comes due, in milliseconds since the Unix epoch.
        until_ms: u64,
    },
    /// Stopped by the debugger, or by a fork at its point.
    Paused,
    /// Nothing left to run until a handler is set off again.
    Done,
    /// Stopped from outside (`runa-rt run stop`): it takes inputs but runs nothing, and its timers
    /// fire no more.
    Stopped,
    /// Given up: the run went past its step budget or its state stopped holding together.
    Failed {
        /// Why.
        error: String,
    },
}

/// One agent running the program: the session's own agent, or a subagent running a job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Thread {
    /// Its index in the run's threads; 0 is the session's own agent.
    pub id: usize,
    /// The job it runs, for a subagent's thread.
    pub job: Option<String>,
    /// The frames running, the innermost last.
    #[serde(rename = "stack")]
    pub list_stack: Vec<Frame>,
    /// What the thread waits on from its agent.
    pub pending: Option<Pending>,
    /// How many turns the agent has ended without answering the pending question.
    pub reminders: usize,
    /// What changed in the rules in force since the agent last heard, to say with its next step.
    #[serde(rename = "notices")]
    pub list_notices: Vec<String>,
    /// The handlers due to run in this thread, in order.
    #[serde(rename = "queue")]
    pub list_queue: Vec<QueuedHandler>,
    /// The timers come due whose tasks are to run in this thread, the session's agent's, in order.
    #[serde(rename = "timers_due", default, skip_serializing_if = "Vec::is_empty")]
    pub list_timers_due: Vec<String>,
    /// Warnings not yet shown to the user.
    #[serde(rename = "warnings")]
    pub list_warnings: Vec<String>,
}

/// A handler due to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedHandler {
    /// The handler's index in the program's handlers.
    pub handler: usize,
    /// What set it off: the path edited, the command run, the prompt; empty for `start` and `idle`.
    pub subject: String,
}

/// A task or handler running: where it is, its slots, its error, what it has kept to run as it ends
/// and the jobs it has started.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    /// The frame's id, unique in the run, as events name it.
    pub id: u64,
    /// The function it runs.
    pub function: FunctionId,
    /// The next instruction, or, while the thread yields or a task it called runs, the one it
    /// yields or calls at.
    pub pc: InstructionId,
    /// Its slots, `null` until written, and the heap of the lists and dicts they hold.
    #[serde(flatten)]
    pub memory: Memory,
    /// While it ends, why: empty when it ran out or returned, else its failure's message.
    pub error: String,
    /// What it returned, once it has.
    pub result: Option<Constant>,
    /// The failure it ends with, which its caller raises again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
    /// The defers kept, the one kept last at the end.
    #[serde(rename = "defers")]
    pub list_defers: Vec<KeptDefer>,
    /// The jobs it started.
    #[serde(rename = "jobs")]
    pub list_jobs: Vec<String>,
    /// How it is ending, once it is.
    pub ending: Option<Ending>,
    /// While it sleeps at a `sleep`, when it wakes, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sleep_until_ms: Option<u64>,
    /// What set a handler off; empty for a task.
    pub subject: String,
    /// What pushed it, and so what its end hands back to.
    pub caller: Caller,
}

/// What pushed a frame, and what its end hands back to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum Caller {
    /// The program's `start`.
    Start,
    /// An event that set a handler off.
    Handler {
        /// The handler's index in the program's handlers.
        handler: usize,
    },
    /// A `call`: the frame below keeps its value in `dest`, or raises its failure.
    Call {
        /// Where the caller keeps the returned value.
        dest: Option<Slot>,
    },
    /// A `spawn`: the frame runs a job, which is done as the frame ends.
    Job {
        /// The job.
        job: String,
    },
    /// A timer come due: the frame runs its task, as a handler runs.
    Timer {
        /// The timer.
        timer: String,
    },
}

/// A defer kept, with copies of the values of the slots it captures as they were when it was kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeptDefer {
    /// The region kept.
    pub region: RegionId,
    /// The captured slots and their values.
    #[serde(rename = "values")]
    pub list_values: Vec<SlotValue>,
}

/// A slot and a value in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SlotValue {
    /// The slot.
    pub slot: Slot,
    /// Its value; `null` for one not written.
    pub value: Option<Constant>,
}

/// How a frame is ending, and how far it has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ending {
    /// Why it ends.
    pub how: EndHow,
    /// How far it has got.
    pub stage: EndStage,
}

/// Why a frame ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndHow {
    /// Its body ran out.
    RanOut,
    /// It reached `return`.
    Returned,
    /// A failure it raised, or a task it called raised, was caught by none of its try regions.
    Failed,
}

/// How far a frame's ending has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum EndStage {
    /// Waiting for the jobs it started.
    Jobs,
    /// About to run its next kept defer, or to be popped when none is left.
    Defers,
    /// Running a defer region.
    InDefer {
        /// The region.
        region: RegionId,
    },
}

/// What a thread waits on from its agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Pending {
    /// A step handed to the agent, done when it ends its turn.
    Step {
        /// The step, as the program wrote it.
        text: String,
        /// The line it is on.
        line: usize,
        /// The file of the line, as the runa-bin's `sources` name it; `None` for source from a
        /// string, and in states saved before programs had many files.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
        /// The job whose subagent the step starts, for a `spawn`'s step.
        job: Option<String>,
        /// The windows the agent has computer use on for the step, from its `on`.
        #[serde(rename = "windows", default, skip_serializing_if = "Vec::is_empty")]
        list_windows: Vec<Window>,
    },
    /// A question the agent is to answer.
    Ask {
        /// What answer it takes.
        form: AskForm,
        /// The question.
        question: String,
        /// The line it is on.
        line: usize,
        /// The file of the line, as the runa-bin's `sources` name it; `None` for source from a
        /// string, and in states saved before programs had many files.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
        /// The answer given so far, taken as the agent ends its turn.
        answer: Option<GivenAnswer>,
        /// For a choice, the options the answer is one of.
        #[serde(rename = "options", default, skip_serializing_if = "Vec::is_empty")]
        list_options: Vec<String>,
        /// For a window or windows, the windows picked among; `None` for any window on screen.
        #[serde(rename = "among", default, skip_serializing_if = "Option::is_none")]
        list_among: Option<Vec<Window>>,
        /// The windows the agent has computer use on for the turn, from its `on`.
        #[serde(rename = "windows", default, skip_serializing_if = "Vec::is_empty")]
        list_windows: Vec<Window>,
        /// The last answer of a choice that was none of its options, said as it is asked again.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rejected: Option<String>,
    },
    /// The agent holds its turn while the thread waits on the clock: a sleep, or a timer, further
    /// off than a hook waits.
    Sleep {
        /// When the wait is over, in milliseconds since the Unix epoch.
        until_ms: u64,
        /// The line of the sleep, or of the `After` or `Every` that set the timer.
        line: usize,
        /// The file of the line, as the runa-bin's `sources` name it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
    },
    /// Jobs to be done before the thread goes on.
    Wait {
        /// The jobs not yet done.
        #[serde(rename = "jobs")]
        list_jobs: Vec<String>,
        /// The line it is on.
        line: usize,
        /// The file of the line, as the runa-bin's `sources` name it; `None` for source from a
        /// string, and in states saved before programs had many files.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
    },
}

/// An answer to a question, with its reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GivenAnswer {
    /// The answer.
    pub value: AnswerValue,
    /// Why.
    pub why: String,
    /// Who answered.
    pub by: AnsweredBy,
}

/// An answer, of the form its question takes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AnswerValue {
    /// Yes or no.
    Yes(bool),
    /// A list of text.
    List(Vec<String>),
    /// Text, or the option a choice takes.
    Text(String),
    /// The windows picked, for a window (none or one) or windows question.
    Picks {
        /// The windows, in the order picked.
        #[serde(rename = "windows")]
        list_windows: Vec<WindowPick>,
    },
}

/// Who answered a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnsweredBy {
    /// The agent, through `runa-rt answer`.
    Agent,
    /// The debugger, in the agent's place.
    Debugger,
    /// A fork, overriding the answer its parent was given.
    Fork,
}

/// A task run beside, by `spawn`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Job {
    /// Its id: `j` and a number.
    pub id: String,
    /// The task it runs.
    pub function: FunctionId,
    /// The task's name.
    pub name: String,
    /// Where it stands.
    pub status: JobStatus,
    /// The subagent running it, once one has taken it.
    pub agent_id: Option<String>,
    /// The thread running it, for a job run in a subagent.
    pub thread: Option<usize>,
    /// What its task returned, or the subagent's last reply when it returned nothing.
    pub result: Option<Constant>,
    /// Why it failed; empty when it did not.
    pub error: String,
    /// The failure it ended with, which reading its result raises.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
}

/// A timer `After` or `Every` set: the task it runs, with copies of its arguments, and when.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Timer {
    /// Its id: `t` and a number.
    pub id: String,
    /// The task it runs.
    pub function: FunctionId,
    /// The task's name.
    pub name: String,
    /// The arguments, copied as the timer was set.
    #[serde(rename = "args")]
    pub list_args: Vec<Constant>,
    /// For `Every`, the interval, in milliseconds; `None` for `After`, which runs once.
    pub every_ms: Option<u64>,
    /// When it next comes due, in milliseconds since the Unix epoch.
    pub due_ms: u64,
    /// Where it stands.
    pub status: TimerStatus,
    /// How many times its task has been started.
    pub firings: u64,
    /// Whether a firing of it is queued or running, so the next one due is skipped.
    pub is_firing: bool,
    /// The line of the `After` or `Every` that set it.
    pub line: usize,
    /// The file of the line, as the runa-bin's `sources` name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

/// Where a timer stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimerStatus {
    /// It comes due at `due_ms`.
    Pending,
    /// An `After` that has come due: it runs no more.
    Done,
    /// Cancelled: it runs no more.
    Cancelled,
}

/// Where a job stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    /// Waiting for a subagent to take it.
    Starting,
    /// Run by a subagent.
    Running,
    /// Run in turn, in the thread that started it, where no subagent can be.
    InTurn,
    /// Ended.
    Done,
}

/// What a run is started with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunOptions {
    /// The run's id.
    pub run_id: String,
    /// The session the run is in.
    pub session_id: Option<String>,
    /// The cookbook the program is.
    pub cookbook: String,
    /// The directory its commands run in.
    pub project: String,
    /// Use or debug.
    pub mode: Mode,
    /// The harness, when known.
    pub harness: Option<String>,
    /// The model, when known.
    pub model: Option<String>,
    /// The run this one is forked from, for a fork.
    pub fork: Option<ForkOrigin>,
    /// Whether a run in debug mode stops at entry, before anything of it runs; runs started before
    /// there was a stop at entry did not.
    #[serde(default, rename = "stop_on_entry")]
    pub stops_on_entry: bool,
    /// The run's arguments: the text given at launch for parameters of the task `start` names, by
    /// name, each read as its parameter's annotation says as the run starts.
    #[serde(default, rename = "args", skip_serializing_if = "BTreeMap::is_empty")]
    pub map_args: BTreeMap<String, String>,
    /// The run's prompt, given as it is launched; `None` when it takes the session's first prompt,
    /// as runs started before there were prompts did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

/// A place in a program: a function and one of its instructions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Place {
    /// The function.
    pub function: FunctionId,
    /// The instruction.
    pub pc: InstructionId,
}

/// A frame about to be pushed: the function it runs, the arguments in its first slots, what pushes
/// it and, for a handler, what set it off.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FrameEntry {
    pub(crate) function: FunctionId,
    pub(crate) list_args: Vec<Constant>,
    pub(crate) caller: Caller,
    pub(crate) subject: String,
}

/// How a frame ends: why, what it returned, or the failure it ends with.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FrameEnd {
    pub(crate) how: EndHow,
    pub(crate) result: Option<Constant>,
    pub(crate) failure: Option<Failure>,
}

impl RunState {
    /// The value of `format`.
    pub const STATE_FORMAT: &'static str = "runa-rt-state";
    /// The snapshot format's version.
    pub const STATE_VERSION: u32 = 2;

    /// A run before its start: no frames, no jobs.
    pub fn new(options: &RunOptions, program_hash: &str) -> RunState {
        RunState {
            format: RunState::STATE_FORMAT.to_string(),
            version: RunState::STATE_VERSION,
            run_id: options.run_id.clone(),
            session_id: options.session_id.clone(),
            cookbook: options.cookbook.clone(),
            project: options.project.clone(),
            program_hash: program_hash.to_string(),
            mode: options.mode,
            harness: options.harness.clone(),
            model: options.model.clone(),
            status: RunStatus::Running,
            seq: 0,
            list_threads: vec![Thread::new(0, None)],
            map_jobs: BTreeMap::new(),
            job_count: 0,
            map_timers: BTreeMap::new(),
            timer_count: 0,
            frame_count: 0,
            is_ruled: false,
            is_idle_fired: false,
            prompt: options.prompt.clone(),
            prompt_by: options.prompt.as_ref().map(|_| PromptSource::Launch),
            is_prompt_told: false,
            is_begun: false,
            debug: DebugState::default(),
        }
    }
}

impl Thread {
    /// A thread with nothing running.
    pub fn new(id: usize, job: Option<String>) -> Thread {
        Thread {
            id,
            job,
            list_stack: Vec::new(),
            pending: None,
            reminders: 0,
            list_notices: Vec::new(),
            list_queue: Vec::new(),
            list_timers_due: Vec::new(),
            list_warnings: Vec::new(),
        }
    }
}

impl AnswerValue {
    /// Whether the answer is of the form a question takes: a choice takes text, which the run
    /// checks against its options as the turn ends, and a single window none or one pick.
    pub fn fits(&self, form: AskForm) -> bool {
        match (self, form) {
            (AnswerValue::Yes(_), AskForm::Yes)
            | (AnswerValue::List(_), AskForm::List)
            | (AnswerValue::Text(_), AskForm::Text | AskForm::Choice)
            | (AnswerValue::Picks { .. }, AskForm::Windows) => true,
            (AnswerValue::Picks { list_windows }, AskForm::Window) => list_windows.len() <= 1,
            _ => false,
        }
    }

    /// An answer from JSON as the debugger or a fork gives it, for a question of a form: `true`,
    /// `false`, `"yes"` or `"no"` for yes or no; an array of strings for a list; a string for text
    /// or a choice; for windows, a window's number in the list asked among, an object with `app`
    /// and `title`, an array of those, or `null` for none.
    ///
    /// # Returns
    ///
    /// The answer, or `None` when the JSON is not of the form.
    pub fn from_json(json: &serde_json::Value, form: AskForm) -> Option<AnswerValue> {
        match (form, json) {
            (AskForm::Yes, serde_json::Value::Bool(yes)) => Some(AnswerValue::Yes(*yes)),
            (AskForm::Yes, serde_json::Value::String(text)) => match text.as_str() {
                "yes" | "true" => Some(AnswerValue::Yes(true)),
                "no" | "false" => Some(AnswerValue::Yes(false)),
                _ => None,
            },
            (AskForm::List, serde_json::Value::Array(list_json)) => list_json
                .iter()
                .map(|item| item.as_str().map(str::to_string))
                .collect::<Option<Vec<String>>>()
                .map(AnswerValue::List),
            (AskForm::Text | AskForm::Choice, serde_json::Value::String(text)) => {
                Some(AnswerValue::Text(text.clone()))
            }
            (AskForm::Window | AskForm::Windows, serde_json::Value::Null) => {
                Some(AnswerValue::Picks {
                    list_windows: Vec::new(),
                })
            }
            (AskForm::Window | AskForm::Windows, serde_json::Value::Array(list_json)) => {
                let list_windows = list_json
                    .iter()
                    .map(WindowPick::from_json)
                    .collect::<Option<Vec<WindowPick>>>()?;
                let answer = AnswerValue::Picks { list_windows };
                answer.fits(form).then_some(answer)
            }
            (AskForm::Window | AskForm::Windows, single) => {
                WindowPick::from_json(single).map(|pick| AnswerValue::Picks {
                    list_windows: vec![pick],
                })
            }
            _ => None,
        }
    }
}

impl JobStatus {
    /// Whether the job has ended.
    pub fn is_done(self) -> bool {
        self == JobStatus::Done
    }
}
