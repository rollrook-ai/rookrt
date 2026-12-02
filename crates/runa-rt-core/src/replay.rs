use crate::error::RunError;
use crate::event::{Event, EventBody, Input, ShResult};
use crate::machine::{Env, Machine};
use crate::shell::RecordedShell;
use crate::state::RunState;
use crate::windows::Window;
use runa_bin::{Constant, RunaBin};

/// Rebuilds a run from its event log: the inputs are fed again, in order, to a run of the same
/// program, with every `sh` given the result the log recorded, and every event the run writes again
/// is checked against the one the log holds.
pub struct Replay<'a> {
    program: &'a RunaBin,
    list_events: &'a [Event],
}

/// Why a log could not be replayed.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ReplayError {
    /// The log is empty, or does not begin with the run's start.
    #[error("the log does not begin with the run's start")]
    NoStart,
    /// The run refused an input the log holds.
    #[error("the run refused the input of event {seq}: {source}")]
    Refused {
        /// The input's event.
        seq: u64,
        /// Why.
        #[source]
        source: RunError,
    },
    /// The run wrote another event than the log holds: the program, or the runtime, is not the one
    /// the log was written by.
    #[error("event {seq} replays differently: the log holds {logged}, the replay wrote {replayed}")]
    Diverged {
        /// The event.
        seq: u64,
        /// The event as logged, as JSON.
        logged: String,
        /// The event as replayed, as JSON; empty for none.
        replayed: String,
    },
    /// A command ran in the replay that the log holds no result for.
    #[error("the log holds no result for the command {command}")]
    MissingResult {
        /// The command.
        command: String,
    },
}

impl<'a> Replay<'a> {
    /// A replay of a log, or of its tail, against the program it ran.
    pub fn new(program: &'a RunaBin, list_events: &'a [Event]) -> Replay<'a> {
        Replay {
            program,
            list_events,
        }
    }

    /// Rebuild a run from its whole log.
    ///
    /// # Errors
    ///
    /// A [`ReplayError`] when the log does not replay to itself.
    pub fn rebuild(&self) -> Result<Machine, ReplayError> {
        self.rebuild_to(None)
    }

    /// Rebuild a run up to an event: its state just after the instruction that wrote it.
    ///
    /// # Errors
    ///
    /// A [`ReplayError`] when the log does not replay to itself up to there.
    pub fn rebuild_to(&self, until: Option<u64>) -> Result<Machine, ReplayError> {
        let Some(Input::Start { options }) = self.list_events.first().and_then(Event::input) else {
            return Err(ReplayError::NoStart);
        };
        let mut machine = Machine::unstarted(self.program.clone(), options);
        self.feed(&mut machine, until)?;
        Ok(machine)
    }

    /// Go on from a saved state with the events of the log past it.
    ///
    /// # Errors
    ///
    /// [`ReplayError::Refused`] with [`RunError::ProgramMismatch`] when the state was saved against
    /// another program, and any other [`ReplayError`] when the tail does not replay to itself.
    pub fn resume(&self, state: RunState) -> Result<Machine, ReplayError> {
        let seq = state.seq;
        let mut machine = Machine::from_state(self.program.clone(), state)
            .map_err(|source| ReplayError::Refused { seq, source })?;
        self.feed(&mut machine, None)?;
        Ok(machine)
    }

    /// Feed the inputs of events past the run's state, checking what it writes against them.
    ///
    /// # Errors
    ///
    /// A [`ReplayError`] when an input is refused or the run writes another event than the log.
    pub fn feed(&self, machine: &mut Machine, until: Option<u64>) -> Result<(), ReplayError> {
        let list_events = self.list_events;
        let from = machine.state().seq;
        let list_results: Vec<ShResult> = list_events
            .iter()
            .filter(|event| event.seq > from && until.is_none_or(|until| event.seq <= until))
            .filter_map(|event| match &event.body {
                EventBody::Sh { result, .. } => Some(result.clone()),
                _ => None,
            })
            .collect();
        let list_found: Vec<Vec<Window>> = list_events
            .iter()
            .filter(|event| event.seq > from && until.is_none_or(|until| event.seq <= until))
            .filter_map(|event| match &event.body {
                EventBody::WindowsFound { list_windows, .. } => Some(list_windows.clone()),
                _ => None,
            })
            .collect();
        let list_answers: Vec<Result<Constant, String>> = list_events
            .iter()
            .filter(|event| event.seq > from && until.is_none_or(|until| event.seq <= until))
            .filter_map(|event| match &event.body {
                EventBody::RollRookCalled {
                    answer, failure, ..
                } => Some(match failure {
                    Some(failure) => Err(failure.clone()),
                    None => Ok(answer.clone().unwrap_or(Constant::None)),
                }),
                _ => None,
            })
            .collect();
        let mut shell =
            RecordedShell::with_windows(list_results, list_found).with_answers(list_answers);
        if let Some(until) = until {
            machine.stop_at(until);
        }
        let mut list_replayed = Vec::new();
        for event in list_events.iter().filter(|event| event.seq > from) {
            if machine.is_stopped() {
                break;
            }
            let Some(input) = event.input() else {
                continue;
            };
            let mut env = Env {
                shell: &mut shell,
                now_ms: event.at_ms,
            };
            machine
                .apply(input.clone(), &mut env)
                .map_err(|source| ReplayError::Refused {
                    seq: event.seq,
                    source,
                })?;
            list_replayed.extend(machine.take_events());
        }
        if let Some(command) = shell.list_missing.first() {
            return Err(ReplayError::MissingResult {
                command: command.clone(),
            });
        }
        let last = machine.state().seq;
        let list_logged = list_events
            .iter()
            .filter(|event| event.seq > from && event.seq <= last);
        for (index, logged) in list_logged.enumerate() {
            let replayed = list_replayed.get(index);
            if replayed != Some(logged) {
                return Err(ReplayError::Diverged {
                    seq: logged.seq,
                    logged: serde_json::to_string(logged).unwrap_or_default(),
                    replayed: replayed
                        .map(|event| serde_json::to_string(event).unwrap_or_default())
                        .unwrap_or_default(),
                });
            }
        }
        Ok(())
    }
}
