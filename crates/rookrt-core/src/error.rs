/// Why an input was refused. A refused input changes nothing and is not written to the log.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RunError {
    /// The run has already started.
    #[error("the run has already started")]
    AlreadyStarted,
    /// The run has not started.
    #[error("the run has not started")]
    NotStarted,
    /// The state was saved against another program.
    #[error("the state was saved against program {expected}, and this is {found}")]
    ProgramMismatch {
        /// The hash the state was saved against.
        expected: String,
        /// The hash of the program given.
        found: String,
    },
    /// No question is waiting on an answer.
    #[error("the playbook is not waiting on an answer from you now")]
    NotWaitingOnAnswer,
    /// The answer is not of the form the question takes.
    #[error("this question wants {wanted}: {hint}")]
    WrongForm {
        /// What the question takes.
        wanted: String,
        /// How to answer it.
        hint: String,
    },
    /// No job of that id is running in a subagent.
    #[error("this run has no job {job} in a subagent")]
    NoSuchJob {
        /// The job named.
        job: String,
    },
    /// A debugger command that changes the run, on a run in use mode.
    #[error("this run is in use mode; start one under the debugger to change it")]
    NotDebugMode,
    /// The run is not stopped.
    #[error("the run is not paused")]
    NotPaused,
    /// No statement begins on, or covers, a line.
    #[error("no statement is on line {line}")]
    NoStatementOnLine {
        /// The line.
        line: usize,
    },
    /// No breakpoint has that id, or is on that line.
    #[error("no breakpoint {what}")]
    NoBreakpoint {
        /// The id or line named.
        what: String,
    },
    /// No variable of that name can be read where the run is.
    #[error("no variable named {name} where the run is")]
    NoVariable {
        /// The name.
        name: String,
    },
    /// Nothing is running to look in.
    #[error("nothing is running in that thread")]
    NothingRunning,
}
