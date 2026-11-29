/// A scope of names: a frame's locals, its parameters or its run names (`error`, `subject`,
/// `agent.model`, `agent.harness`), its agent's context and memory, or the program's globals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeKind {
    /// The frame's variables that are not parameters.
    Locals,
    /// The frame's parameters.
    Parameters,
    /// The names every frame reads: `error`, `subject`, `agent.model`, `agent.harness`.
    Run,
    /// The program's globals.
    Globals,
    /// The agent of the frame's thread: its `model`, its `context` (the conversation's entries)
    /// and its `memory` (the files its harness loads), as they are now.
    Agent,
}

/// A scope: its kind, and the frame it is of (none for the globals).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScopeRef {
    /// The frame, by runa-rt's id; `None` for the globals.
    pub frame: Option<u64>,
    /// The kind.
    pub kind: ScopeKind,
}

/// What a `variablesReference` names: a scope, or the parts of one variable of a scope (a list's
/// items, a command's `ok`, `out` and `code`, a job's `status`, `result` and `error`).
///
/// A reference is worked out from the run, not kept: the same frame and scope give the same number
/// on any connection, and in `runa-rt debug-request`, which keeps nothing between requests. A part
/// names its variable by its place among the scope's names, in order, so it holds while the run
/// stays stopped, as the protocol asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reference {
    /// A scope.
    Scope(ScopeRef),
    /// The parts of the `index`-th variable of a scope.
    Part {
        /// The scope.
        scope: ScopeRef,
        /// The variable's place among its names.
        index: usize,
    },
}

impl ScopeKind {
    fn code(self) -> u64 {
        match self {
            ScopeKind::Locals => 1,
            ScopeKind::Parameters => 2,
            ScopeKind::Run => 3,
            ScopeKind::Globals => 4,
            ScopeKind::Agent => 5,
        }
    }

    fn of_code(code: u64) -> Option<ScopeKind> {
        match code {
            1 => Some(ScopeKind::Locals),
            2 => Some(ScopeKind::Parameters),
            3 => Some(ScopeKind::Run),
            4 => Some(ScopeKind::Globals),
            5 => Some(ScopeKind::Agent),
            _ => None,
        }
    }
}

impl ScopeRef {
    /// The globals.
    pub const GLOBALS: ScopeRef = ScopeRef {
        frame: None,
        kind: ScopeKind::Globals,
    };

    fn code(self) -> u64 {
        let frame_part = self.frame.map_or(0, |frame| frame + 1);
        frame_part * Reference::REFERENCE_KINDS + self.kind.code()
    }

    fn of_code(code: u64) -> Option<ScopeRef> {
        let kind = ScopeKind::of_code(code % Reference::REFERENCE_KINDS)?;
        let frame_part = code / Reference::REFERENCE_KINDS;
        let frame = frame_part.checked_sub(1);
        let is_globals = kind == ScopeKind::Globals;
        (frame.is_none() == is_globals).then_some(ScopeRef { frame, kind })
    }
}

impl Reference {
    /// How many codes a frame's scopes take.
    pub const REFERENCE_KINDS: u64 = 8;
    /// How many variables a scope's parts can name.
    pub const REFERENCE_PARTS: u64 = 4096;
    /// Where the numbers naming parts begin, past every scope's.
    pub const REFERENCE_PART_BASE: u64 = 1 << 40;

    /// The reference's number, as the protocol carries it.
    pub fn number(self) -> u64 {
        match self {
            Reference::Scope(scope) => scope.code(),
            Reference::Part { scope, index } => {
                let index = u64::try_from(index).unwrap_or(Reference::REFERENCE_PARTS - 1);
                Reference::REFERENCE_PART_BASE
                    + scope.code() * Reference::REFERENCE_PARTS
                    + index
                    + 1
            }
        }
    }

    /// The reference a number names.
    ///
    /// # Returns
    ///
    /// The reference, or `None` for a number no reference has.
    pub fn of_number(number: u64) -> Option<Reference> {
        if number >= Reference::REFERENCE_PART_BASE {
            let rest = number - Reference::REFERENCE_PART_BASE;
            let index = (rest % Reference::REFERENCE_PARTS).checked_sub(1)?;
            let scope = ScopeRef::of_code(rest / Reference::REFERENCE_PARTS)?;
            return Some(Reference::Part {
                scope,
                index: usize::try_from(index).ok()?,
            });
        }
        ScopeRef::of_code(number).map(Reference::Scope)
    }

    /// Whether a variable at a place in a scope can be named by a part reference.
    pub fn can_name_part(index: usize) -> bool {
        u64::try_from(index).is_ok_and(|index| index + 1 < Reference::REFERENCE_PARTS)
    }
}
