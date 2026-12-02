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
    /// The run has begun, so its prompt can no longer change.
    #[error(
        "the run has begun, and its prompt is fixed; give the prompt before anything runs, as while it is stopped at entry"
    )]
    PromptFixed,
    /// No question is waiting on an answer.
    #[error("the cookbook is not waiting on an answer from you now")]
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
    /// No statement begins on, or covers, a line of a file.
    #[error("no statement is on line {line}{}", RunError::of_file(.file.as_deref()))]
    NoStatementOnLine {
        /// The line.
        line: usize,
        /// The file, as the program's sources name it; `None` for the entry.
        file: Option<String>,
    },
    /// No source of the program has that name, or ends in it.
    #[error("the program has no file {file}; its files are {files}")]
    NoFile {
        /// The file named.
        file: String,
        /// The program's files, joined by `, `.
        files: String,
    },
    /// More than one source of the program ends in that name.
    #[error("{file} names more than one file of the program: {files}; give its path")]
    AmbiguousFile {
        /// The file named.
        file: String,
        /// The files it names, joined by `, `.
        files: String,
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
    /// A parameter of the start task was given no value at launch.
    #[error("task {task} takes {parameter}; give it a value")]
    MissingArgument {
        /// The task `start` names.
        task: String,
        /// The parameter with no value.
        parameter: String,
    },
    /// An argument was given at launch for a parameter the start task does not take.
    #[error("task {task} takes no parameter {name}; it takes {takes}")]
    UnknownArgument {
        /// The task `start` names.
        task: String,
        /// The name given.
        name: String,
        /// The parameters the task takes, or `none`.
        takes: String,
    },
    /// An argument given at launch is not of the type its parameter takes.
    #[error("task {task} takes {parameter}, and the value given does not do: {message}")]
    BadArgument {
        /// The task.
        task: String,
        /// The parameter.
        parameter: String,
        /// What the value is not.
        message: String,
    },
    /// The text given is not the expression or Python literal it should be.
    #[error("{message}")]
    BadExpression {
        /// What it is not.
        message: String,
    },
    /// An expression evaluated for the debugger raised a failure.
    #[error("{kind}: {message}")]
    Evaluation {
        /// The failure's kind.
        kind: String,
        /// Its message.
        message: String,
    },
    #[error("this program starts no task, so it takes no arguments")]
    ArgumentsWithoutStart,
    #[error("the cookbook is not waiting on the clock now")]
    NotSleeping,
    #[error("the run is stopped")]
    Stopped,
}

impl RunError {
    /// ` of FILE` for a file named, nothing for the entry.
    fn of_file(file: Option<&str>) -> String {
        file.map(|file| format!(" of {file}")).unwrap_or_default()
    }
}
