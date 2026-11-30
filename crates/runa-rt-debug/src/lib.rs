//! runa-rt-debug, the Runa debug protocol and runa-rt's server for it. The protocol is shaped
//! like the Debug Adapter Protocol: the same envelope, framing and standard requests, with a run's
//! threads, frames, scopes and variables mapped onto DAP's, and requests of runa-rt's own for
//! answering in the agent's place, for a run's data flow (context, fork, diff) and for the agent's
//! own context window and memory, and for asking a copy of the agent. runa-rt serves it
//! on a unix socket per run (`runa-rt debug-serve`) and one request at a time (`runa-rt
//! debug-request`); runa-gdb is its client. See runa-gdb's `docs/protocol.md`.

mod codec;
mod event_map;
mod listing;
mod protocol;
mod reference;
mod server;
mod session;

pub use codec::{Codec, CodecError};
pub use event_map::EventMapper;
pub use listing::Listing;
pub use protocol::{
    AddBreakpointArguments, AgentAskArguments, AgentContextArguments, AnswerArguments, AnswerBody,
    AttachArguments, Breakpoint, BreakpointEventBody, BreakpointListBody, BreakpointsBody,
    Capabilities, Command, ContextArguments, ContinuedBody, DataBreakpoint,
    DataBreakpointInfoArguments, DataBreakpointInfoBody, DiffArguments, EvaluateArguments,
    EvaluateBody, EventMessage, EventName, EventsArguments, EventsBody, ExceptionBreakpointsFilter,
    ExceptionFilterOptions, Exchange, FileLineTexts, ForkArguments, ForkBody, InspectBody,
    Instruction, LineTexts, Message, OutputBody, RemoveBreakpointArguments, Request, Response,
    ResumeBody, Scope, ScopesArguments, ScopesBody, SetBreakpointsArguments,
    SetDataBreakpointsArguments, SetExceptionBreakpointsArguments, SetPromptArguments,
    SetPromptBody, SetVariableArguments, SetVariableBody, Source, SourceArguments, SourceBody,
    SourceBreakpoint, StackFrame, StackTraceArguments, StackTraceBody, StoppedBody, TerminatedBody,
    Thread, ThreadArguments, ThreadEventBody, ThreadsBody, Variable, VariablesArguments,
    VariablesBody,
};
pub use reference::{Reference, ScopeKind, ScopeRef};
pub use server::{DebugServer, ServeError};
pub use session::{DebugSession, RunTarget, SessionError};
