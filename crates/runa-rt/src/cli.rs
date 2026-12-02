use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

/// The Runa runtime: runs a cookbook's compiled program between a code agent's turns, driven
/// by the agent's hooks, and keeps every run as an append-only event log.
#[derive(Debug, Parser)]
#[command(name = "runa-rt", version)]
pub struct Cli {
    /// Where runs are kept; else `RUNA_RT_STATE_DIR`, else `$XDG_STATE_HOME/runa-rt`, else
    /// `~/.local/state/runa-rt`.
    #[arg(long, global = true)]
    pub state_dir: Option<PathBuf>,
    /// What to do.
    #[command(subcommand)]
    pub command: Command,
}

/// A command.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Start or manage runs.
    Run {
        /// What to do with runs.
        #[command(subcommand)]
        command: RunCommand,
    },
    /// Take one hook payload on stdin and print what the harness expects.
    Hook {
        /// The harness the hook fires in.
        harness: Harness,
        /// The hook event; else the payload's `hook_event_name`.
        event: Option<String>,
    },
    /// Answer the question the cookbook asked.
    Answer(AnswerArgs),
    /// Hold the agent's turn while the cookbook waits on the clock: return when the time comes, or
    /// after nine minutes at most.
    Wait {
        /// The run.
        #[command(flatten)]
        target: Target,
        /// The job whose subagent holds the turn.
        #[arg(long)]
        job: Option<String>,
    },
    /// Move a run on as time passes: its timers come due and a sleep ends. Print, as JSON, what the
    /// agent is to be handed, which the caller hands it, and when the run is next due.
    Tick {
        /// The run.
        #[command(flatten)]
        target: Target,
        /// The job whose thread goes on; the session's own agent's by default.
        #[arg(long)]
        job: Option<String>,
    },
    /// List, as JSON, the runs whose session's own agent waits on the clock, each with its session and
    /// when it is next due; changes nothing.
    Due,
    /// Note in a run's log that rook gave up waking its idle agent for a time come due.
    WakeMissed {
        /// The run.
        #[command(flatten)]
        target: Target,
        /// The time it tried to wake the agent for, in milliseconds since the Unix epoch.
        #[arg(long)]
        due_ms: u64,
        /// How many times it tried.
        #[arg(long)]
        tries: u32,
    },
    /// Show where a run stands.
    Status {
        /// The run.
        #[command(flatten)]
        target: Target,
        /// Print it as JSON, as the debugger's `inspect` does.
        #[arg(long)]
        json: bool,
    },
    /// Print the context at a point of a run: variables, steps told, answers, commands.
    Context(ContextArgs),
    /// Print the agent's context window and memory at a point of a run, as JSON.
    AgentContext(AgentContextArgs),
    /// Fork a run at an event, with another answer or a variable changed.
    Fork(ForkArgs),
    /// Compare two runs' data flow.
    Diff {
        /// The first run.
        run_a: String,
        /// The second run.
        run_b: String,
    },
    /// Print a run's events, one JSON line each.
    Events {
        /// The run.
        #[command(flatten)]
        target: Target,
        /// Only those after this event.
        #[arg(long, default_value_t = 0)]
        after: u64,
    },
    /// Rebuild a run from its log alone and check it matches its snapshot.
    Replay {
        /// The run.
        #[command(flatten)]
        target: Target,
    },
    /// Serve the debug protocol for a run on a unix socket, until stopped.
    DebugServe {
        /// The run.
        #[command(flatten)]
        target: Target,
        /// The socket; `debug/<hash of the run id>.sock` in the state directory by default.
        #[arg(long)]
        socket: Option<PathBuf>,
        /// Stop once the first connection ends.
        #[arg(long)]
        once: bool,
    },
    /// Carry out one debug protocol request on a run; print its response and the events it caused.
    DebugRequest {
        /// The run.
        #[command(flatten)]
        target: Target,
        /// The request, as JSON: `{"seq": 1, "type": "request", "command": "threads"}`.
        #[arg(long)]
        json: String,
    },
    /// A debugger command on a run, on this machine.
    Debug {
        /// The run.
        #[command(flatten)]
        target: Target,
        /// The command.
        #[command(subcommand)]
        command: DebugArgs,
    },
}

/// What to do with runs.
#[derive(Debug, Subcommand)]
pub enum RunCommand {
    /// Start a run of a program, as the run its session drives.
    Start(StartArgs),
    /// List the runs kept.
    List,
    /// Stop a run: it runs nothing more, its timers come due no more, and a hook or `runa-rt wait`
    /// waiting on its clock returns.
    Stop {
        /// The run.
        #[command(flatten)]
        target: Target,
    },
    /// Print the task a program starts and the parameters it takes, whose values a run is launched
    /// with, as JSON.
    Params {
        /// The compiled program.
        #[arg(long)]
        program: PathBuf,
    },
}

/// What a run starts with.
#[derive(Debug, Args)]
pub struct StartArgs {
    /// The compiled program.
    #[arg(long)]
    pub program: PathBuf,
    /// The session the run is in.
    #[arg(long)]
    pub session: String,
    /// The cookbook the program is; the program's file name by default.
    #[arg(long)]
    pub cookbook: Option<String>,
    /// The directory its commands run in; the current one by default.
    #[arg(long)]
    pub project: Option<PathBuf>,
    /// Use or debug; debug when `RUNA_RT_MODE` or `ROOK_CAW_MODE` is `debug`.
    #[arg(long)]
    pub mode: Option<ModeArg>,
    /// The harness the agent runs in, when known.
    #[arg(long)]
    pub harness: Option<Harness>,
    /// The model the agent runs on, when known.
    #[arg(long)]
    pub model: Option<String>,
    /// The run's id; one is made from the session and the time by default.
    #[arg(long)]
    pub run_id: Option<String>,
    /// In debug mode, run straight on instead of stopping before the first statement; also when
    /// `RUNA_RT_STOP_ON_ENTRY` is `0`, `false` or `no`.
    #[arg(long)]
    pub no_stop_on_entry: bool,
    /// The run's arguments: a JSON object giving parameters of the task `start` names their values,
    /// each a string read as its parameter's annotation says (any other JSON value as its JSON
    /// text); from `RUNA_RT_ARGS` when not given.
    #[arg(long)]
    pub args: Option<String>,
    /// The run's prompt, the words it starts from, which the program reads as `prompt`; from
    /// `RUNA_RT_PROMPT` when neither this nor `--prompt-file` is given. Without one, the run takes
    /// the session's first prompt.
    #[arg(long, conflicts_with = "prompt_file")]
    pub prompt: Option<String>,
    /// A file holding the run's prompt, `-` for standard input, for a long one.
    #[arg(long)]
    pub prompt_file: Option<PathBuf>,
}

/// The run a command acts on: else the session `RUNA_RT_SESSION` names, else the one the hooks last
/// saw in this tmux pane, else the agent `ROOK_AGENT_ID` names.
#[derive(Debug, Args, Clone)]
pub struct Target {
    /// The run a session drives.
    #[arg(long, conflicts_with = "run")]
    pub session: Option<String>,
    /// A run by its id.
    #[arg(long)]
    pub run: Option<String>,
}

/// A point of a run to show the context at.
#[derive(Debug, Args)]
pub struct ContextArgs {
    /// The run.
    #[command(flatten)]
    pub target: Target,
    /// Just after this event.
    #[arg(long, conflicts_with = "at")]
    pub seq: Option<u64>,
    /// Just after the run was at an instruction: `FUNCTION:PC`, or `FUNCTION:PC#HIT` for the HIT-th
    /// time; FUNCTION is a function's id or name.
    #[arg(long)]
    pub at: Option<String>,
}

/// A point of a run to show the agent's context and memory at.
#[derive(Debug, Args)]
pub struct AgentContextArgs {
    /// The point.
    #[command(flatten)]
    pub point: ContextArgs,
    /// The job whose subagent's context to show; the session's own agent's by default.
    #[arg(long)]
    pub job: Option<String>,
    /// At most this many conversation entries, the latest: 200 by default, 1000 at most.
    #[arg(long)]
    pub limit: Option<usize>,
}

/// An answer.
#[derive(Debug, Args)]
pub struct AnswerArgs {
    /// The run.
    #[command(flatten)]
    pub target: Target,
    /// Yes or no, for a yes-or-no question.
    pub verdict: Option<Verdict>,
    /// An item of a list answer; repeatable.
    #[arg(long = "item")]
    pub list_items: Vec<String>,
    /// An empty list, or no window.
    #[arg(long)]
    pub none: bool,
    /// A text answer.
    #[arg(long, conflicts_with = "choice")]
    pub text: Option<String>,
    /// The option a choice is answered with.
    #[arg(long)]
    pub choice: Option<String>,
    /// A window picked, by its number in the list the question gives; repeatable.
    #[arg(long = "window")]
    pub list_windows: Vec<usize>,
    /// The app of a window picked where the question gives no list; repeatable, with `--title`.
    #[arg(long = "app")]
    pub list_apps: Vec<String>,
    /// The title of the window of the `--app` before it.
    #[arg(long = "title")]
    pub list_titles: Vec<String>,
    /// The reason for the answer.
    #[arg(long)]
    pub why: String,
    /// The job the question is from, as a subagent running one is told.
    #[arg(long)]
    pub job: Option<String>,
}

/// A fork to make.
#[derive(Debug, Args)]
pub struct ForkArgs {
    /// The run forked.
    #[arg(long)]
    pub run: String,
    /// The event to fork at: an answer to replace, or the point after which to change a variable.
    #[arg(long)]
    pub seq: u64,
    /// The new answer, as JSON: `true`, `["a", "b"]`, `"text"`, a window's number, `null`.
    #[arg(long, conflicts_with = "set")]
    pub answer: Option<String>,
    /// The new answer's reason.
    #[arg(long, default_value = "")]
    pub why: String,
    /// A variable to change: `NAME=VALUE`, the value a Python literal (`"2.4"`, `3`, `["a"]`).
    #[arg(long)]
    pub set: Option<String>,
    /// The job whose thread the variable is in.
    #[arg(long)]
    pub job: Option<String>,
    /// The session the new run is in, which it then drives.
    #[arg(long)]
    pub session: Option<String>,
    /// The new run's id; the parent's with `-fork` by default.
    #[arg(long)]
    pub run_id: Option<String>,
}

/// A debugger command.
#[derive(Debug, Subcommand)]
pub enum DebugArgs {
    /// Set a breakpoint: `LINE` (in the entry), `FILE:LINE`, `ask`, or `on EVENT [PATTERN]`.
    Break {
        /// What to stop on.
        #[arg(num_args = 1..=3, required = true)]
        list_words: Vec<String>,
    },
    /// Stop after a variable is written.
    Watch {
        /// The variable.
        name: String,
    },
    /// Remove a breakpoint by its id.
    Delete {
        /// The id.
        id: usize,
    },
    /// Remove the breakpoints on a line: `LINE` (in the entry) or `FILE:LINE`.
    Clear {
        /// The line.
        place: String,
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
    /// Give a variable of the innermost frame a value, a Python literal.
    Set {
        /// The variable.
        name: String,
        /// The value, a Python literal: `"text"`, `3`, `["a", "b"]`, `None`.
        value: String,
        /// The job whose thread it is in.
        #[arg(long)]
        job: Option<String>,
    },
    /// Answer the question the run waits on, in the agent's place, as JSON.
    Answer {
        /// The answer.
        value: String,
        /// Why.
        #[arg(long, default_value = "")]
        why: String,
        /// The job the question is from.
        #[arg(long)]
        job: Option<String>,
    },
    /// Give the run its prompt, or another, before it begins: while it is stopped at entry.
    Prompt {
        /// The prompt.
        prompt: String,
    },
    /// Show everything: frames, pending, breakpoints, jobs, the latest trace.
    Inspect,
    /// Show the breakpoints.
    Info,
    /// Show the frames, innermost first.
    Backtrace {
        /// The job whose thread to show.
        #[arg(long)]
        job: Option<String>,
    },
    /// Show a Python expression's value where the run is: a variable, a global, a built-in name, or
    /// any expression of them.
    Print {
        /// The expression.
        name: String,
        /// The job whose thread to look in.
        #[arg(long)]
        job: Option<String>,
    },
}

/// A harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Harness {
    /// Claude Code.
    Claude,
    /// Codex.
    Codex,
    /// Antigravity CLI, `agy`.
    Agy,
}

/// A run's mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ModeArg {
    /// Carried through by the runtime.
    Use,
    /// Under the debugger.
    Debug,
}

/// Yes or no.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Verdict {
    /// Yes.
    Yes,
    /// No.
    No,
}

impl Harness {
    /// The harness's name, as the runtime keeps it.
    pub fn name(self) -> &'static str {
        match self {
            Harness::Claude => "claude",
            Harness::Codex => "codex",
            Harness::Agy => "agy",
        }
    }
}
