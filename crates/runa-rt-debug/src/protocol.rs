use runa_rt_core::{BreakTarget, ForkChange, Pending};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use std::collections::BTreeMap;

/// A message of the debug protocol, in the Debug Adapter Protocol's envelope: a request, the
/// response to one, or an event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    /// A request from the client.
    Request(Request),
    /// The server's response to a request.
    Response(Response),
    /// Something the server tells the client unasked.
    Event(EventMessage),
}

/// A request: a command and its arguments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// The request's number, from its sender.
    pub seq: u64,
    /// The command, by its protocol name (see [`Command`]).
    pub command: String,
    /// The command's arguments; left out for a command that takes none.
    #[serde(default, skip_serializing_if = "Json::is_null")]
    pub arguments: Json,
}

/// The response to a request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    /// The response's number, from the server.
    pub seq: u64,
    /// The request it answers.
    pub request_seq: u64,
    /// Whether the request was carried out.
    pub success: bool,
    /// The request's command.
    pub command: String,
    /// Why it was not carried out, when it was not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// What the command gives; left out for one that gives nothing.
    #[serde(default, skip_serializing_if = "Json::is_null")]
    pub body: Json,
}

/// An event: `stopped`, `continued`, `output`, `terminated`, `thread`, `breakpoint`, `initialized`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventMessage {
    /// The event's number, from the server.
    pub seq: u64,
    /// What happened.
    pub event: String,
    /// The event's fields.
    #[serde(default, skip_serializing_if = "Json::is_null")]
    pub body: Json,
}

/// What one request gave: its response, and the events the request caused, in order. It is what
/// `runa-rt debug-request` prints and what a relay carries back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Exchange {
    /// The response.
    pub response: Response,
    /// The events, after the response.
    #[serde(rename = "events", default)]
    pub list_events: Vec<EventMessage>,
}

/// A command of the protocol: the Debug Adapter Protocol's own, then runa-rt's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Command {
    /// What the server can do; answered by the `initialized` event.
    Initialize,
    /// Begin debugging the served run; from then on the connection is told every event.
    Attach,
    /// Refused: a debugged session is started with `runa-gdb start`.
    Launch,
    /// The client has set its breakpoints.
    ConfigurationDone,
    /// End the connection.
    Disconnect,
    /// The run's threads: the session's own agent, and each subagent running a job.
    Threads,
    /// A thread's frames, innermost first.
    StackTrace,
    /// A frame's scopes: its locals, its parameters, the run's names, the globals.
    Scopes,
    /// The variables of a scope, or the parts of a variable.
    Variables,
    /// The program's source.
    Source,
    /// Replace the line breakpoints.
    SetBreakpoints,
    /// Replace the `ask` and event breakpoints, as exception filters.
    SetExceptionBreakpoints,
    /// What a watch on a variable would be.
    DataBreakpointInfo,
    /// Replace the watches.
    SetDataBreakpoints,
    /// Go on to the next breakpoint.
    Continue,
    /// Go on to the next statement of this frame, over calls.
    Next,
    /// Go on to the next statement anywhere, into calls.
    StepIn,
    /// Go on until this frame ends.
    StepOut,
    /// Stop at the next statement.
    Pause,
    /// Give a variable of the innermost frame a value.
    SetVariable,
    /// The value of a name where a frame is.
    Evaluate,
    /// The whole run, as `runa-rt status --json` shows it.
    Inspect,
    /// Every breakpoint, of every kind.
    Breakpoints,
    /// Add one breakpoint.
    AddBreakpoint,
    /// Remove a breakpoint by its id, or those on a line.
    RemoveBreakpoint,
    /// Answer the question the run waits on, in the agent's place.
    Answer,
    /// The context at a point of the run.
    Context,
    /// Fork the run at an event, with another answer or variable.
    Fork,
    /// Compare the run with another.
    Diff,
    /// The events the run wrote after one.
    Events,
    /// The agent's own context window and memory at a point of the run.
    AgentContext,
    /// Ask a copy of the run's agent, made where the run stands, a question.
    AgentAsk,
    /// Give the run its prompt, or another, before it begins.
    SetPrompt,
}

impl Command {
    /// The command a request names, if it is one of the protocol's.
    pub fn named(name: &str) -> Option<Command> {
        serde_json::from_value(Json::String(name.to_string())).ok()
    }

    /// The command's protocol name.
    pub fn name(self) -> String {
        match serde_json::to_value(self) {
            Ok(Json::String(name)) => name,
            _ => String::new(),
        }
    }

    /// Whether the command moves the run on from a stop.
    pub fn is_resume(self) -> bool {
        matches!(
            self,
            Command::Continue | Command::Next | Command::StepIn | Command::StepOut
        )
    }
}

impl Request {
    /// A request of a command with its arguments, numbered `seq`.
    pub fn new(seq: u64, command: Command, arguments: Json) -> Request {
        Request {
            seq,
            command: command.name(),
            arguments,
        }
    }
}

/// The names of the events the server sends.
pub struct EventName;

impl EventName {
    /// After `initialize`: the client may set its breakpoints.
    pub const EVENT_INITIALIZED: &'static str = "initialized";
    /// The run stopped.
    pub const EVENT_STOPPED: &'static str = "stopped";
    /// The run went on from a stop.
    pub const EVENT_CONTINUED: &'static str = "continued";
    /// Something the run told, answered, ran, warned of or failed on.
    pub const EVENT_OUTPUT: &'static str = "output";
    /// Nothing is left to run, or the run gave up.
    pub const EVENT_TERMINATED: &'static str = "terminated";
    /// A subagent's thread started or ended.
    pub const EVENT_THREAD: &'static str = "thread";
    /// A breakpoint was set or cleared.
    pub const EVENT_BREAKPOINT: &'static str = "breakpoint";
}

/// The arguments of `continue`, `next`, `stepIn`, `stepOut` and `pause`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadArguments {
    /// The thread; the run moves as one, so it is only checked.
    #[serde(default)]
    pub thread_id: Option<usize>,
}

/// The arguments of `attach`: anything, of which runa-rt reads one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachArguments {
    /// `false` to go on with a run stopped at entry, as `continue` would; left out or `true`
    /// leaves the run as it is.
    #[serde(default)]
    pub stop_on_entry: Option<bool>,
}

/// The arguments of `stackTrace`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StackTraceArguments {
    /// The thread.
    pub thread_id: usize,
    /// The first frame to give, innermost being 0.
    #[serde(default)]
    pub start_frame: Option<usize>,
    /// How many frames to give; all when left out or 0.
    #[serde(default)]
    pub levels: Option<usize>,
}

/// The arguments of `scopes`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopesArguments {
    /// The frame.
    pub frame_id: u64,
}

/// The arguments of `variables`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VariablesArguments {
    /// The scope or variable whose variables to give.
    pub variables_reference: u64,
}

/// The arguments of `source`: the file by its reference, or by its name or path; the entry's
/// when neither is given.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceArguments {
    /// The file's reference, as a stack frame's `source` gives it: 1 for the entry, and one more
    /// for each file after it in the runa-bin's `sources`.
    #[serde(default)]
    pub source_reference: Option<u64>,
    /// The file, by its reference, name or path.
    #[serde(default)]
    pub source: Option<Source>,
}

/// A source, as stack frames and breakpoints name it: one of the program's files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    /// The file's name, as the runa-bin's `sources` name it (`optimize/diagnose.runa`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its path, when the client knows one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The reference `source` reads it by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_reference: Option<u64>,
}

/// A line breakpoint as `setBreakpoints` asks for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceBreakpoint {
    /// The line.
    pub line: usize,
}

/// The arguments of `setBreakpoints`: every line breakpoint the run is to have in one file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetBreakpointsArguments {
    /// The file, by its reference, name or path; the entry when left out. Only that file's line
    /// breakpoints are replaced.
    #[serde(default)]
    pub source: Option<Source>,
    /// The breakpoints.
    #[serde(rename = "breakpoints", default)]
    pub list_breakpoints: Vec<SourceBreakpoint>,
}

/// One filter of `setExceptionBreakpoints` with its condition.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExceptionFilterOptions {
    /// The filter: `ask`, or `event`.
    pub filter_id: String,
    /// For `event`, the event and an optional pattern: `edit CHANGELOG.md`, `command`, `prompt`.
    #[serde(default)]
    pub condition: Option<String>,
}

/// The arguments of `setExceptionBreakpoints`: every `ask` and event breakpoint the run is to have.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetExceptionBreakpointsArguments {
    /// The filters switched on with no condition: `ask`.
    #[serde(rename = "filters", default)]
    pub list_filters: Vec<String>,
    /// The filters with a condition: one `event` for each event breakpoint.
    #[serde(rename = "filterOptions", default)]
    pub list_filter_options: Vec<ExceptionFilterOptions>,
}

/// The arguments of `dataBreakpointInfo`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataBreakpointInfoArguments {
    /// The scope the variable is in, when it was found in one.
    #[serde(default)]
    pub variables_reference: Option<u64>,
    /// The variable.
    pub name: String,
}

/// What `dataBreakpointInfo` gives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataBreakpointInfoBody {
    /// The watch's id: the variable's name.
    pub data_id: Option<String>,
    /// What it watches.
    pub description: String,
    /// What it stops on: writes.
    #[serde(rename = "accessTypes")]
    pub list_access_types: Vec<String>,
    /// Whether it lasts across runs: no.
    pub can_persist: bool,
}

/// A watch as `setDataBreakpoints` asks for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataBreakpoint {
    /// The variable's name, as `dataBreakpointInfo` gave it.
    pub data_id: String,
}

/// The arguments of `setDataBreakpoints`: every watch the run is to have.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetDataBreakpointsArguments {
    /// The watches.
    #[serde(rename = "breakpoints", default)]
    pub list_breakpoints: Vec<DataBreakpoint>,
}

/// The arguments of `setVariable`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetVariableArguments {
    /// The scope the variable is in: the innermost frame's locals or parameters; 0 for the
    /// innermost frame of the agent's thread, or of `job`'s.
    #[serde(default)]
    pub variables_reference: u64,
    /// The variable.
    pub name: String,
    /// Its new value: JSON (`"2.4.1"`, `["a"]`, `true`), or bare text.
    pub value: String,
    /// With no reference, the job whose thread the variable is in.
    #[serde(default)]
    pub job: Option<String>,
}

/// The arguments of `evaluate`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvaluateArguments {
    /// A name: a variable, a variable's part (`check.out`), a global, `error`, `subject`,
    /// `agent.model` or `agent.harness`.
    pub expression: String,
    /// The frame to read it in; the session's own agent's innermost when left out.
    #[serde(default)]
    pub frame_id: Option<u64>,
    /// Where the client asks from; not used.
    #[serde(default)]
    pub context: Option<String>,
    /// The job whose innermost frame to read it in, when no frame is named.
    #[serde(default)]
    pub job: Option<String>,
}

/// The arguments of `addBreakpoint`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddBreakpointArguments {
    /// What it stops on, as runa-rt keeps it: `{"type": "line", "line": 5}` (in the entry),
    /// `{"type": "line", "line": 5, "file": "optimize/diagnose.runa"}`, `{"type": "ask"}`,
    /// `{"type": "event", "event": "edit", "pattern": "*.md"}`, `{"type": "watch", "name": "n"}`.
    pub target: BreakTarget,
}

/// The arguments of `removeBreakpoint`: a breakpoint's id, or a line of a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RemoveBreakpointArguments {
    /// The breakpoint with this id.
    Id {
        /// The id.
        id: usize,
    },
    /// The breakpoints on this line.
    Line {
        /// The line.
        line: usize,
        /// The file, by name or the end of its path; the entry when left out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
    },
}

/// The arguments of `answer`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AnswerArguments {
    /// The answer, as JSON: `true`, `["a", "b"]`, `"text"`.
    pub value: Json,
    /// Why; runa-rt says it came from the debugger when left out.
    #[serde(default)]
    pub why: Option<String>,
    /// The job the question is from; the session's own agent's when left out.
    #[serde(default)]
    pub job: Option<String>,
}

/// The arguments of `setPrompt`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetPromptArguments {
    /// The prompt: the words the run starts from.
    pub prompt: String,
}

/// What `setPrompt` gives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetPromptBody {
    /// The run's prompt now.
    pub prompt: String,
}

/// The arguments of `context`: a point, or the end of the run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextArguments {
    /// Just after this event.
    #[serde(default)]
    pub seq: Option<u64>,
    /// Just after the run was at an instruction: `FUNCTION:PC` or `FUNCTION:PC#HIT`, FUNCTION a
    /// function's id or name.
    #[serde(default)]
    pub at: Option<String>,
}

/// The arguments of `agentContext`: a point, or the end of the run; the agent whose context to
/// read; and how many conversation entries at most.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentContextArguments {
    /// Just after this event.
    #[serde(default)]
    pub seq: Option<u64>,
    /// Just after the run was at an instruction: `FUNCTION:PC` or `FUNCTION:PC#HIT`.
    #[serde(default)]
    pub at: Option<String>,
    /// The job whose subagent's context to read; the session's own agent's when left out.
    #[serde(default)]
    pub job: Option<String>,
    /// At most this many entries, the latest: 200 when left out, 1000 at most.
    #[serde(default)]
    pub limit: Option<usize>,
}

/// The arguments of `agentAsk`: the question, the copy to go on asking, and the agent to copy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentAskArguments {
    /// The question.
    pub question: String,
    /// The copy's session an earlier `agentAsk` gave, to ask it a follow-up; a new copy of the
    /// agent when left out.
    #[serde(default)]
    pub fork: Option<String>,
    /// The job whose agent to copy; the session's own agent when left out.
    #[serde(default)]
    pub job: Option<String>,
}

/// The arguments of `fork`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkArguments {
    /// The event to fork at: an answer to replace, or the point after which to change a variable.
    pub seq: u64,
    /// What changes, as runa-rt keeps it: `{"type": "answer", "value": false, "why": "…"}`,
    /// `{"type": "variable", "name": "n", "value": "2", "job": null}`, `{"type": "nothing"}`.
    pub change: ForkChange,
    /// The session the new run is in, which it then drives.
    #[serde(default)]
    pub session: Option<String>,
    /// The new run's id; the parent's with `-fork` by default.
    #[serde(default)]
    pub run_id: Option<String>,
}

/// What `fork` gives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForkBody {
    /// The new run.
    pub run: String,
    /// The run forked.
    pub parent: String,
    /// The session the new run is in.
    pub session: Option<String>,
    /// What the new run hands the agent first, if anything.
    pub instruction: Option<String>,
}

/// The arguments of `diff`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffArguments {
    /// The run compared with.
    pub other: String,
    /// The run compared; the served one when left out.
    #[serde(default)]
    pub base: Option<String>,
}

/// The arguments of `events`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventsArguments {
    /// The last event the client has; none for only the run's last event's number.
    #[serde(default)]
    pub after_seq: Option<u64>,
}

/// What `events` gives.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventsBody {
    /// The events the run wrote after the one asked from, as protocol events.
    #[serde(rename = "events")]
    pub list_events: Vec<EventMessage>,
    /// The run's last event's number.
    pub last_seq: u64,
}

/// What `initialize` gives: what the server can do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    /// `configurationDone` is taken.
    pub supports_configuration_done_request: bool,
    /// `setVariable` is taken.
    pub supports_set_variable: bool,
    /// `dataBreakpointInfo` and `setDataBreakpoints` are taken: watches.
    pub supports_data_breakpoints: bool,
    /// `evaluate` reads names for hovers.
    pub supports_evaluate_for_hovers: bool,
    /// Exception filters take conditions: event breakpoints.
    pub supports_exception_filter_options: bool,
    /// The exception filters: `ask` and `event`.
    #[serde(rename = "exceptionBreakpointFilters")]
    pub list_exception_breakpoint_filters: Vec<ExceptionBreakpointsFilter>,
}

/// An exception filter the server offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExceptionBreakpointsFilter {
    /// Its id.
    pub filter: String,
    /// What a client shows for it.
    pub label: String,
    /// What it does.
    pub description: String,
    /// Whether it takes a condition.
    pub supports_condition: bool,
    /// What its condition is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition_description: Option<String>,
}

impl Capabilities {
    /// The filter that stops before every `ask`.
    pub const FILTER_ASK: &'static str = "ask";
    /// The filter that stops when an event sets a handler off.
    pub const FILTER_EVENT: &'static str = "event";

    /// What runa-rt's server can do.
    pub fn runa_rt() -> Capabilities {
        Capabilities {
            supports_configuration_done_request: true,
            supports_set_variable: true,
            supports_data_breakpoints: true,
            supports_evaluate_for_hovers: true,
            supports_exception_filter_options: true,
            list_exception_breakpoint_filters: vec![
                ExceptionBreakpointsFilter {
                    filter: Capabilities::FILTER_ASK.to_string(),
                    label: "Every ask".to_string(),
                    description: "Stop before every question the program asks".to_string(),
                    supports_condition: false,
                    condition_description: None,
                },
                ExceptionBreakpointsFilter {
                    filter: Capabilities::FILTER_EVENT.to_string(),
                    label: "On an event".to_string(),
                    description: "Stop before a handler an event sets off".to_string(),
                    supports_condition: true,
                    condition_description: Some(
                        "the event and an optional pattern: edit CHANGELOG.md".to_string(),
                    ),
                },
            ],
        }
    }
}

/// A thread as `threads` gives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    /// Its id: runa-rt's thread number plus one.
    pub id: usize,
    /// `agent`, or `job j1 (task)`.
    pub name: String,
}

/// What `threads` gives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadsBody {
    /// The threads.
    #[serde(rename = "threads")]
    pub list_threads: Vec<Thread>,
}

/// A frame as `stackTrace` gives it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StackFrame {
    /// Its id: runa-rt's frame id, unique in the run.
    pub id: u64,
    /// The task or handler it runs.
    pub name: String,
    /// The file it is in.
    pub source: Option<Source>,
    /// The line of its next instruction.
    pub line: usize,
    /// The file of the line, as the runa-bin's `sources` name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// That instruction's column.
    pub column: usize,
    /// Where the instruction's span ends.
    pub end_line: Option<usize>,
    /// The column it ends at.
    pub end_column: Option<usize>,
    /// `FUNCTION:PC`, as `context` takes it.
    pub instruction_pointer_reference: String,
    /// The line's text, for a client without the source.
    pub line_text: String,
}

/// What `stackTrace` gives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StackTraceBody {
    /// The frames, innermost first.
    #[serde(rename = "stackFrames")]
    pub list_stack_frames: Vec<StackFrame>,
    /// How many frames the thread has.
    pub total_frames: usize,
}

/// A scope as `scopes` gives it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    /// `Locals`, `Parameters`, `Run`, `Agent` or `Globals`.
    pub name: String,
    /// `locals`, `arguments` or `globals`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation_hint: Option<String>,
    /// The reference `variables` reads it by.
    pub variables_reference: u64,
    /// How many variables it holds.
    pub named_variables: usize,
    /// Whether reading it is slow: only `Agent`'s, which reads the agent's transcript.
    pub expensive: bool,
}

/// What `scopes` gives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopesBody {
    /// The scopes.
    #[serde(rename = "scopes")]
    pub list_scopes: Vec<Scope>,
}

/// A variable as `variables`, `evaluate` and `setVariable` give it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Variable {
    /// Its name; a list's items are `[0]`, `[1]`, ….
    pub name: String,
    /// Its value as shown: text quoted, a list as JSON, an answer as yes or no.
    pub value: String,
    /// Its kind: `text`, `list`, `answer`, `command`, `job`.
    #[serde(rename = "type")]
    pub kind: String,
    /// The reference its parts are read by; 0 when it has none.
    pub variables_reference: u64,
    /// The expression `evaluate` reads it by.
    pub evaluate_name: String,
}

impl Variable {
    /// A value as a debugger shows it: text quoted, a list as JSON, an answer as yes or no, a
    /// command by how it exited, a job by its id (the server adds its status and result), a loop's
    /// own bookkeeping by where it is.
    pub fn shown_value(value: &runa_rt_core::Value) -> String {
        match value {
            runa_rt_core::Value::Text { text } => serde_json::to_string(text).unwrap_or_default(),
            runa_rt_core::Value::List { list_items } => {
                serde_json::to_string(list_items).unwrap_or_default()
            }
            runa_rt_core::Value::Answer { yes } => runa_rt_core::Value::yes_or_no(*yes).to_string(),
            runa_rt_core::Value::Command { ok, code, .. } => {
                format!("{}, exit {code}", if *ok { "ok" } else { "failed" })
            }
            runa_rt_core::Value::Job { job } => format!("job {job}"),
            runa_rt_core::Value::Cursor { list_items, next } => {
                format!("item {next} of {}", list_items.len())
            }
            runa_rt_core::Value::Counter { count } => format!("round {count}"),
        }
    }
}

/// What `variables` gives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VariablesBody {
    /// The variables.
    #[serde(rename = "variables")]
    pub list_variables: Vec<Variable>,
}

/// What `evaluate` gives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvaluateBody {
    /// The value as shown.
    pub result: String,
    /// Its kind.
    #[serde(rename = "type")]
    pub kind: String,
    /// The reference its parts are read by; 0 when it has none.
    pub variables_reference: u64,
    /// The value as runa-rt keeps it.
    pub value: Json,
}

/// What `setVariable` gives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetVariableBody {
    /// The new value as shown.
    pub value: String,
    /// Its kind.
    #[serde(rename = "type")]
    pub kind: String,
    /// The reference its parts are read by; 0 when it has none.
    pub variables_reference: u64,
}

/// What `source` gives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceBody {
    /// The file's text.
    pub content: String,
    /// `text/x-runa`, the type Runa source keeps from its old name.
    pub mime_type: String,
}

/// A breakpoint as `setBreakpoints`, `setExceptionBreakpoints` and `setDataBreakpoints` give it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Breakpoint {
    /// runa-rt's id for it, when it was set.
    pub id: Option<usize>,
    /// Whether it was set.
    pub verified: bool,
    /// Its line, for a line breakpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    /// The file of its line, as the runa-bin's `sources` name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Why it was not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// What the `set…Breakpoints` requests give.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BreakpointsBody {
    /// One for each breakpoint asked for, in order.
    #[serde(rename = "breakpoints")]
    pub list_breakpoints: Vec<Breakpoint>,
}

/// What the agent is handed as a run goes on: what whoever holds the agent's pane types into it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Instruction {
    /// The text to hand the agent.
    pub text: String,
    /// The thread it is for: 1 for the session's own agent.
    pub thread_id: usize,
    /// The job it is for, when it is a subagent's.
    pub job: Option<String>,
}

/// What `continue`, `next`, `stepIn` and `stepOut` give.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeBody {
    /// Whether every thread went on: always, the run moves as one.
    pub all_threads_continued: bool,
    /// What the run now hands the agent, if anything.
    pub instruction: Option<Instruction>,
}

/// Lines of a file, by their numbers, for a client without the source.
pub type LineTexts = BTreeMap<usize, String>;

/// Lines of each file, by the file's name as the runa-bin's `sources` name it.
pub type FileLineTexts = BTreeMap<String, LineTexts>;

/// What `inspect` gives.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InspectBody {
    /// The run, as `runa-rt status --json` shows it.
    pub run: runa_rt_core::Inspection,
    /// The text of each line of the entry the run names.
    #[serde(rename = "lines")]
    pub map_lines: LineTexts,
    /// The text of each line the run names, file by file, the entry's included.
    #[serde(rename = "files", default)]
    pub map_files: FileLineTexts,
}

/// What `breakpoints`, `addBreakpoint` and `removeBreakpoint` give.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BreakpointListBody {
    /// Every breakpoint, as runa-rt keeps it.
    #[serde(rename = "breakpoints")]
    pub list_breakpoints: Vec<runa_rt_core::Breakpoint>,
    /// The breakpoint added, for `addBreakpoint`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<runa_rt_core::Breakpoint>,
    /// The text of each line of the entry a breakpoint is on.
    #[serde(rename = "lines")]
    pub map_lines: LineTexts,
    /// The text of each line a breakpoint is on, file by file, the entry's included.
    #[serde(rename = "files", default)]
    pub map_files: FileLineTexts,
    /// The program's entry file, as the runa-bin's `sources` name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
}

/// What `answer` gives.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AnswerBody {
    /// What the thread waits on now, the answer in it.
    pub pending: Option<Pending>,
    /// Whether the run is stopped, so it takes the answer as it goes on (`continue`, `step`, …)
    /// rather than as the agent ends its turn.
    #[serde(default)]
    pub stopped: bool,
}

/// What a `stopped` event says.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoppedBody {
    /// `breakpoint`, `data breakpoint`, `step`, `pause` or `entry` (a fork at its point).
    pub reason: String,
    /// The reason in runa-rt's words: `breakpoint 2`, `watch on version`, `next`.
    pub description: String,
    /// The thread that stopped.
    pub thread_id: usize,
    /// Whether every thread stopped: always, the run stops as one.
    pub all_threads_stopped: bool,
    /// The breakpoint or watch that stopped it.
    #[serde(rename = "hitBreakpointIds")]
    pub list_hit_breakpoint_ids: Vec<usize>,
    /// The line it stopped before.
    pub line: Option<usize>,
    /// The file of the line, as the runa-bin's `sources` name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The program's entry file, as the runa-bin's `sources` name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// That line's text.
    pub line_text: Option<String>,
    /// The task or handler it stopped in.
    pub function: Option<String>,
    /// The log event this was.
    pub log_seq: u64,
}

/// What a `continued` event says.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContinuedBody {
    /// The thread that went on.
    pub thread_id: usize,
    /// Whether every thread went on: always.
    pub all_threads_continued: bool,
    /// The command that moved it on.
    pub by: String,
    /// The log event this was.
    pub log_seq: u64,
}

/// What an `output` event says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputBody {
    /// `console` for what the agent was told or answered, `stdout` for a command, `important` for
    /// a warning, `stderr` for an error.
    pub category: String,
    /// The line shown.
    pub output: String,
    /// The line of the program it happened on.
    pub line: Option<usize>,
    /// The file of the line, as the runa-bin's `sources` name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The log event, as runa-rt wrote it.
    pub data: Json,
    /// The log event this was.
    pub log_seq: u64,
}

/// What a `terminated` event says.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminatedBody {
    /// `done`, or `failed`; a done run goes on when a handler is set off again.
    pub status: String,
    /// The log event this was.
    pub log_seq: u64,
}

/// What a `thread` event says.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadEventBody {
    /// `started` or `exited`.
    pub reason: String,
    /// The thread.
    pub thread_id: usize,
    /// The log event this was.
    pub log_seq: u64,
}

/// What a `breakpoint` event says.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BreakpointEventBody {
    /// `new` or `removed`.
    pub reason: String,
    /// The breakpoint.
    pub breakpoint: Breakpoint,
    /// The log event this was.
    pub log_seq: u64,
}

impl EventMessage {
    /// The log event an event came from, when it came from one.
    pub fn log_seq(&self) -> Option<u64> {
        self.body.get("logSeq").and_then(Json::as_u64)
    }
}
